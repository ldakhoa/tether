#import "TSBPrivate.h"

#import <os/lock.h>

@implementation TSBDisplay {
    id _descriptor;
    NSUUID *_token;
    dispatch_queue_t _queue;
    os_unfair_lock _lock;
    BOOL _usesScreenCallbacks;  // guarded by _lock
    BOOL _registered;           // guarded by _lock
}

static id _Nullable TSBSurfaceOrNil(id value) {
    // CoreSimulator hands out IOSurface objects; anything else means the API changed.
    return [value isKindOfClass:NSClassFromString(@"IOSurface")] ? value : nil;
}

/// Lower is more likely the main screen. A foldable (iPhone Duo) has two class-0 screens: the one
/// CoreSimulator names "primary" (screen 1) is the one lit after boot; the other is "primary-1".
static NSInteger TSBMainDisplayRank(id descriptor) {
    if (![descriptor respondsToSelector:@selector(screenProperties)]) return NSIntegerMax - 1;
    id properties = [(id<TSBSimScreen>)descriptor screenProperties];
    if ([properties respondsToSelector:@selector(deviceName)] && [[(id<TSBSimScreenProperties>)properties deviceName] isEqual:@"primary"]) return -1;
    if ([properties respondsToSelector:@selector(screenID)]) return [(id<TSBSimScreenProperties>)properties screenID];
    return NSIntegerMax - 1;
}

+ (instancetype)mainDisplayOfDevice:(TSBDevice *)device error:(NSError **)error {
    id simDevice = device.simDevice;
    if (!TSBRequireObjectResponds(simDevice, @[ @"io" ], @"SimDevice", error)) {
        return nil;
    }
    @try {
        id io = [(id<TSBSimDevice>)simDevice io];
        if (!TSBRequireObjectResponds(io, @[ @"ioPorts" ], @"SimDeviceIO", error)) {
            return nil;
        }
        NSArray *ports = [(id<TSBSimDeviceIO>)io ioPorts];
        id best = nil;
        NSInteger bestRank = NSIntegerMax;
        for (id port in ports) {
            if (![port respondsToSelector:@selector(descriptor)]) continue;
            id descriptor = [(id<TSBSimDeviceIOPort>)port descriptor];
            if (![descriptor respondsToSelector:@selector(framebufferSurface)] || ![descriptor respondsToSelector:@selector(state)]) continue;
            id state = [(id<TSBSimDisplayDescriptor>)descriptor state];
            if (![state respondsToSelector:@selector(displayClass)]) continue;
            // Display class 0 is the device's own screen; others are CarPlay and external displays.
            if ([(id<TSBSimDisplayDescriptorState>)state displayClass] != 0) continue;
            NSInteger rank = TSBMainDisplayRank(descriptor);
            if (rank < bestRank) {
                best = descriptor;
                bestRank = rank;
            }
        }
        if (best) return [[self alloc] initWithDescriptor:best];
        if (error) *error = TSBMakeError(TSBErrorOperationFailed, @"The simulator has no main display. Is it booted?", nil);
        return nil;
    } @catch (NSException *exception) {
        if (error) *error = TSBErrorFromException(exception, @"Finding the main display");
        return nil;
    }
}

- (instancetype)initWithDescriptor:(id)descriptor {
    self = [super init];
    if (!self) return nil;
    _descriptor = descriptor;
    _token = [NSUUID UUID];
    _queue = dispatch_queue_create("dev.tether.simulator.display", dispatch_queue_attr_make_with_qos_class(DISPATCH_QUEUE_SERIAL, QOS_CLASS_USER_INTERACTIVE, 0));
    _lock = OS_UNFAIR_LOCK_INIT;
    return self;
}

- (void)dealloc {
    [self stop];
}

- (IOSurface *)framebufferSurface {
    @try {
        return TSBSurfaceOrNil([(id<TSBSimDisplayIOSurfaceRenderable>)_descriptor framebufferSurface]);
    } @catch (NSException *exception) {
        return nil;
    }
}

- (NSString *)callbackKind {
    os_unfair_lock_lock(&_lock);
    BOOL screen = _usesScreenCallbacks;
    os_unfair_lock_unlock(&_lock);
    return screen ? @"screen" : @"legacy";
}

- (BOOL)startWithFrameHandler:(void (^)(void))frameHandler surfaceHandler:(void (^)(IOSurface *))surfaceHandler error:(NSError **)error {
    [self stop];
    id descriptor = _descriptor;
    NSUUID *token = _token;
    dispatch_queue_t queue = _queue;

    // Newer CoreSimulator: SimScreen delivers frames and surface changes on our queue.
    if ([descriptor respondsToSelector:@selector(registerScreenCallbacksWithUUID:callbackQueue:frameCallback:surfacesChangedCallback:propertiesChangedCallback:)] &&
        [descriptor respondsToSelector:@selector(unregisterScreenCallbacksWithUUID:)]) {
        @try {
            [(id<TSBSimScreen>)descriptor registerScreenCallbacksWithUUID:token
                callbackQueue:queue
                frameCallback:^{
                    frameHandler();
                }
                surfacesChangedCallback:^(id framebuffer, id masked) {
                    surfaceHandler(TSBSurfaceOrNil(framebuffer));
                }
                propertiesChangedCallback:^(id properties) {
                }];
            os_unfair_lock_lock(&_lock);
            _usesScreenCallbacks = YES;
            _registered = YES;
            os_unfair_lock_unlock(&_lock);
            return YES;
        } @catch (NSException *exception) {
            @try {
                [(id<TSBSimScreen>)descriptor unregisterScreenCallbacksWithUUID:token];
            } @catch (NSException *ignored) {
            }
        }
    }

    // Older CoreSimulator: damage rectangles mean a new frame. These callbacks run on a
    // CoreSimulator queue, so hop to ours to keep delivery serial.
    if (![descriptor respondsToSelector:@selector(registerCallbackWithUUID:damageRectanglesCallback:)] ||
        ![descriptor respondsToSelector:@selector(registerCallbackWithUUID:ioSurfacesChangeCallback:)]) {
        if (error) *error = TSBMakeError(TSBErrorAPIMismatch, @"The simulator display offers no frame callbacks this version of Tether understands.", nil);
        return NO;
    }
    @try {
        [(id<TSBSimDisplayIOSurfaceRenderable>)descriptor registerCallbackWithUUID:token
                                                          ioSurfacesChangeCallback:^(id surface) {
                                                              id checked = TSBSurfaceOrNil(surface);
                                                              dispatch_async(queue, ^{
                                                                  surfaceHandler(checked);
                                                              });
                                                          }];
        [(id<TSBSimDisplayRenderable>)descriptor registerCallbackWithUUID:token
                                                damageRectanglesCallback:^(NSArray *rects) {
                                                    dispatch_async(queue, ^{
                                                        frameHandler();
                                                    });
                                                }];
        os_unfair_lock_lock(&_lock);
        _usesScreenCallbacks = NO;
        _registered = YES;
        os_unfair_lock_unlock(&_lock);
        return YES;
    } @catch (NSException *exception) {
        os_unfair_lock_lock(&_lock);
        _registered = YES;
        os_unfair_lock_unlock(&_lock);
        [self stop];
        if (error) *error = TSBErrorFromException(exception, @"Registering for display frames");
        return NO;
    }
}

- (void)stop {
    os_unfair_lock_lock(&_lock);
    BOOL registered = _registered;
    BOOL screen = _usesScreenCallbacks;
    _registered = NO;
    os_unfair_lock_unlock(&_lock);
    if (!registered) return;

    id descriptor = _descriptor;
    NSUUID *token = _token;
    @try {
        if (screen) {
            [(id<TSBSimScreen>)descriptor unregisterScreenCallbacksWithUUID:token];
        } else {
            if ([descriptor respondsToSelector:@selector(unregisterIOSurfacesChangeCallbackWithUUID:)]) {
                [(id<TSBSimDisplayIOSurfaceRenderable>)descriptor unregisterIOSurfacesChangeCallbackWithUUID:token];
            }
            if ([descriptor respondsToSelector:@selector(unregisterDamageRectanglesCallbackWithUUID:)]) {
                [(id<TSBSimDisplayRenderable>)descriptor unregisterDamageRectanglesCallbackWithUUID:token];
            }
        }
    } @catch (NSException *exception) {
    }
}

@end
