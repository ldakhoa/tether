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

static id _Nullable TSBScreenProperties(id descriptor) {
    return [descriptor respondsToSelector:@selector(screenProperties)] ? [(id<TSBSimScreen>)descriptor screenProperties] : nil;
}

/// Whether the guest has the screen's backlight on. A screen without backlight information (older
/// CoreSimulator, or a device with one screen) counts as lit.
static BOOL TSBScreenIsLit(id descriptor) {
    id properties = TSBScreenProperties(descriptor);
    if (![properties respondsToSelector:@selector(backlight)]) return YES;
    id backlight = [(id<TSBSimScreenProperties>)properties backlight];
    if (![backlight respondsToSelector:@selector(state)]) return YES;
    return [(id<TSBSimScreenBacklight>)backlight state] > 0;
}

/// Lower is more likely the screen in use. A foldable (iPhone Duo) has two class-0 screens and
/// lights one: the cover ("primary", screen 1) when closed, the inner ("primary-1", screen 3) when
/// open. Both report power on, so the backlight decides. With neither lit (mid-fold), "primary".
NSInteger TSBScreenRank(NSInteger screenID, BOOL isPrimary, BOOL isLit) {
    // Lit screens first, lowest ID first (both can be lit for a moment during a fold).
    if (isLit) return screenID - 1000000;
    if (isPrimary) return -1;
    return screenID;
}

static NSInteger TSBMainDisplayRank(id descriptor) {
    id properties = TSBScreenProperties(descriptor);
    if (!properties) return NSIntegerMax - 1;
    NSInteger screenID = [properties respondsToSelector:@selector(screenID)] ? [(id<TSBSimScreenProperties>)properties screenID] : 100000;
    BOOL primary = [properties respondsToSelector:@selector(deviceName)] && [[(id<TSBSimScreenProperties>)properties deviceName] isEqual:@"primary"];
    return TSBScreenRank(screenID, primary, TSBScreenIsLit(descriptor));
}

/// The class-0 screen descriptors of the device, by screen ID.
static NSArray *_Nullable TSBIntegratedScreens(TSBDevice *device, NSError **error) {
    id simDevice = device.simDevice;
    if (!TSBRequireObjectResponds(simDevice, @[ @"io" ], @"SimDevice", error)) return nil;
    id io = [(id<TSBSimDevice>)simDevice io];
    if (!TSBRequireObjectResponds(io, @[ @"ioPorts" ], @"SimDeviceIO", error)) return nil;
    NSMutableArray *found = [NSMutableArray array];
    for (id port in [(id<TSBSimDeviceIO>)io ioPorts]) {
        if (![port respondsToSelector:@selector(descriptor)]) continue;
        id descriptor = [(id<TSBSimDeviceIOPort>)port descriptor];
        if (![descriptor respondsToSelector:@selector(framebufferSurface)] || ![descriptor respondsToSelector:@selector(state)]) continue;
        id state = [(id<TSBSimDisplayDescriptor>)descriptor state];
        if (![state respondsToSelector:@selector(displayClass)]) continue;
        // Display class 0 is the device's own screen; others are CarPlay and external displays.
        if ([(id<TSBSimDisplayDescriptorState>)state displayClass] != 0) continue;
        [found addObject:descriptor];
    }
    [found sortUsingComparator:^NSComparisonResult(id a, id b) {
        unsigned int ia = [TSBScreenProperties(a) respondsToSelector:@selector(screenID)] ? [(id<TSBSimScreenProperties>)TSBScreenProperties(a) screenID] : UINT_MAX;
        unsigned int ib = [TSBScreenProperties(b) respondsToSelector:@selector(screenID)] ? [(id<TSBSimScreenProperties>)TSBScreenProperties(b) screenID] : UINT_MAX;
        return ia < ib ? NSOrderedAscending : ia > ib ? NSOrderedDescending : NSOrderedSame;
    }];
    return found;
}

+ (instancetype)mainDisplayOfDevice:(TSBDevice *)device error:(NSError **)error {
    @try {
        NSArray *screens = TSBIntegratedScreens(device, error);
        if (!screens) return nil;
        id best = nil;
        NSInteger bestRank = NSIntegerMax;
        for (id descriptor in screens) {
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

+ (NSArray<TSBDisplay *> *)integratedDisplaysOfDevice:(TSBDevice *)device error:(NSError **)error {
    @try {
        NSArray *screens = TSBIntegratedScreens(device, error);
        if (!screens) return nil;
        NSMutableArray *displays = [NSMutableArray arrayWithCapacity:screens.count];
        for (id descriptor in screens) [displays addObject:[[self alloc] initWithDescriptor:descriptor]];
        return displays;
    } @catch (NSException *exception) {
        if (error) *error = TSBErrorFromException(exception, @"Listing the displays");
        return nil;
    }
}

- (NSInteger)screenID {
    @try {
        id properties = TSBScreenProperties(_descriptor);
        return [properties respondsToSelector:@selector(screenID)] ? [(id<TSBSimScreenProperties>)properties screenID] : -1;
    } @catch (NSException *exception) {
        return -1;
    }
}

- (NSString *)deviceName {
    @try {
        id properties = TSBScreenProperties(_descriptor);
        return [properties respondsToSelector:@selector(deviceName)] ? [(id<TSBSimScreenProperties>)properties deviceName] : nil;
    } @catch (NSException *exception) {
        return nil;
    }
}

- (CGSize)pixelSize {
    @try {
        id properties = TSBScreenProperties(_descriptor);
        return [properties respondsToSelector:@selector(pixelSize)] ? [(id<TSBSimScreenProperties>)properties pixelSize] : CGSizeZero;
    } @catch (NSException *exception) {
        return CGSizeZero;
    }
}

- (BOOL)isLit {
    @try {
        return TSBScreenIsLit(_descriptor);
    } @catch (NSException *exception) {
        return YES;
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
    return [self startWithFrameHandler:frameHandler surfaceHandler:surfaceHandler propertiesHandler:nil error:error];
}

- (BOOL)startWithFrameHandler:(void (^)(void))frameHandler surfaceHandler:(void (^)(IOSurface *))surfaceHandler propertiesHandler:(void (^)(void))propertiesHandler error:(NSError **)error {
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
                    // Fires when the guest turns this screen's backlight on or off.
                    if (propertiesHandler) propertiesHandler();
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
