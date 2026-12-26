#import "TSBPrivate.h"

#import <os/lock.h>

static BOOL TSBDebugLogging(void) {
    static BOOL enabled;
    static dispatch_once_t once;
    dispatch_once(&once, ^{
        enabled = getenv("TETHER_SIM_DEBUG") != NULL;
    });
    return enabled;
}

static NSString *_Nullable TSBStringOrNil(id value) {
    return [value isKindOfClass:NSString.class] ? value : nil;
}

static NSArray<NSString *> *TSBStrings(id value) {
    if (![value isKindOfClass:NSArray.class]) return @[];
    NSMutableArray<NSString *> *strings = [NSMutableArray array];
    for (id entry in (NSArray *)value) {
        NSString *string = TSBStringOrNil(entry);
        if (string) [strings addObject:string];
    }
    return [strings copy];
}

/// The built-in screens a device type's `capabilities.plist` lists, without booting a device.
static NSUInteger TSBIntegratedScreenCount(id value) {
    if (![value isKindOfClass:NSDictionary.class]) return 0;
    id capabilities = ((NSDictionary *)value)[@"capabilities"];
    if (![capabilities isKindOfClass:NSDictionary.class]) return 0;
    id displays = ((NSDictionary *)capabilities)[@"displays"];
    if (![displays isKindOfClass:NSArray.class]) return 0;
    NSUInteger count = 0;
    for (id display in (NSArray *)displays) {
        if (![display isKindOfClass:NSDictionary.class]) continue;
        if ([TSBStringOrNil(((NSDictionary *)display)[@"displayType"]) isEqualToString:@"integrated"]) count += 1;
    }
    return count;
}

// MARK: - TSBDeviceInfo

@implementation TSBDeviceInfo

- (instancetype)initWithSimDevice:(id)simDevice {
    self = [super init];
    if (!self) return nil;
    _runtimeArchitectures = @[];
    id<TSBSimDevice> device = simDevice;
    @try {
        _udid = [device.UDID.UUIDString copy] ?: @"";
        _name = [TSBStringOrNil(device.name) copy] ?: @"";
        _state = (NSUInteger)device.state;
        _available = [device respondsToSelector:@selector(available)] ? device.available : YES;

        id<TSBSimRuntime> runtime = [device respondsToSelector:@selector(runtime)] ? device.runtime : nil;
        if (runtime) {
            if ([runtime respondsToSelector:@selector(identifier)]) _runtimeIdentifier = [TSBStringOrNil(runtime.identifier) copy];
            if ([runtime respondsToSelector:@selector(versionString)]) _runtimeVersion = [TSBStringOrNil(runtime.versionString) copy];
            if ([runtime respondsToSelector:@selector(platformIdentifier)]) _runtimePlatformIdentifier = [TSBStringOrNil(runtime.platformIdentifier) copy];
            if ([runtime respondsToSelector:@selector(buildVersionString)]) _runtimeBuild = [TSBStringOrNil(runtime.buildVersionString) copy];
            if ([runtime respondsToSelector:@selector(supportedArchStrings)]) _runtimeArchitectures = TSBStrings(runtime.supportedArchStrings);
            if ([runtime respondsToSelector:@selector(root)]) {
                id root = runtime.root;
                if ([root isKindOfClass:NSURL.class]) _runtimeRoot = [[(NSURL *)root path] copy];
                else if ([root isKindOfClass:NSString.class]) _runtimeRoot = [root copy];
            }
        }
        if ([device respondsToSelector:@selector(dataPath)]) {
            id dataPath = device.dataPath;
            if ([dataPath isKindOfClass:NSURL.class]) _dataPath = [[(NSURL *)dataPath path] copy];
            else if ([dataPath isKindOfClass:NSString.class]) _dataPath = [dataPath copy];
        }
        if ([device respondsToSelector:@selector(logPath)]) {
            id logPath = device.logPath;
            if ([logPath isKindOfClass:NSURL.class]) _logPath = [[(NSURL *)logPath path] copy];
            else if ([logPath isKindOfClass:NSString.class]) _logPath = [logPath copy];
        }
        id<TSBSimDeviceType> type = [device respondsToSelector:@selector(deviceType)] ? device.deviceType : nil;
        if (type) {
            if ([type respondsToSelector:@selector(identifier)]) _deviceTypeIdentifier = [TSBStringOrNil(type.identifier) copy];
            if ([type respondsToSelector:@selector(name)]) _deviceTypeName = [TSBStringOrNil(type.name) copy];
            if ([type respondsToSelector:@selector(productFamily)]) _productFamily = [TSBStringOrNil(type.productFamily) copy];
            if ([type respondsToSelector:@selector(modelIdentifier)]) _modelIdentifier = [TSBStringOrNil(type.modelIdentifier) copy];
            if ([type respondsToSelector:@selector(mainScreenScale)]) _mainScreenScale = type.mainScreenScale;
            if ([type respondsToSelector:@selector(capabilities)]) _integratedScreenCount = TSBIntegratedScreenCount(type.capabilities);
            if ([type respondsToSelector:@selector(supportsFeature:)]) {
                _supportsFaceID = [type supportsFeature:@"com.apple.pearl-id"];
                _supportsTouchID = [type supportsFeature:@"com.apple.touch-id"];
            }
        }
    } @catch (NSException *exception) {
        if (TSBDebugLogging()) NSLog(@"[tether-sim] reading device info raised %@", exception);
        if (!_udid) _udid = @"";
        if (!_name) _name = @"";
    }
    return self;
}

- (NSString *)description {
    return [NSString stringWithFormat:@"<TSBDeviceInfo %@ %@ state=%lu %@>", _name, _udid, (unsigned long)_state, _runtimeVersion];
}

@end

// MARK: - TSBDevice

@implementation TSBDevice

- (instancetype)initWithSimDevice:(id)simDevice {
    self = [super init];
    if (!self) return nil;
    _simDevice = simDevice;
    @try {
        _udid = [((id<TSBSimDevice>)simDevice).UDID.UUIDString copy] ?: @"";
    } @catch (NSException *exception) {
        _udid = @"";
    }
    return self;
}

- (TSBDeviceInfo *)info {
    return [[TSBDeviceInfo alloc] initWithSimDevice:_simDevice];
}

static dispatch_queue_t TSBLifecycleQueue(void) {
    static dispatch_queue_t queue;
    static dispatch_once_t once;
    dispatch_once(&once, ^{
        queue = dispatch_queue_create("dev.tether.simulator.lifecycle", DISPATCH_QUEUE_SERIAL);
    });
    return queue;
}

- (void)bootWithCompletion:(void (^)(NSError *))completion {
    [self bootWithEnvironment:@{} completion:completion];
}

- (void)bootWithEnvironment:(NSDictionary<NSString *, NSString *> *)environment completion:(void (^)(NSError *))completion {
    NSError *error = nil;
    if (!TSBRequireObjectResponds(_simDevice, @[ @"bootAsyncWithOptions:completionQueue:completionHandler:" ], @"SimDevice", &error)) {
        completion(error);
        return;
    }
    @try {
        // "persist": the simulator keeps running after this process exits, like `simctl boot`.
        NSMutableDictionary *options = [@{ @"persist" : @YES } mutableCopy];
        if (environment.count > 0) options[@"env"] = environment;
        [(id<TSBSimDevice>)_simDevice bootAsyncWithOptions:options
                                           completionQueue:TSBLifecycleQueue()
                                         completionHandler:^(NSError *bootError) {
                                             completion(bootError ? TSBMakeError(TSBErrorOperationFailed, bootError.localizedDescription ?: @"Boot failed.", bootError) : nil);
                                         }];
    } @catch (NSException *exception) {
        completion(TSBErrorFromException(exception, @"Booting"));
    }
}

- (void)shutdownWithCompletion:(void (^)(NSError *))completion {
    NSError *error = nil;
    if (!TSBRequireObjectResponds(_simDevice, @[ @"shutdownAsyncWithCompletionQueue:completionHandler:" ], @"SimDevice", &error)) {
        completion(error);
        return;
    }
    @try {
        [(id<TSBSimDevice>)_simDevice shutdownAsyncWithCompletionQueue:TSBLifecycleQueue()
                                                     completionHandler:^(NSError *shutdownError) {
                                                         completion(shutdownError ? TSBMakeError(TSBErrorOperationFailed, shutdownError.localizedDescription ?: @"Shutdown failed.", shutdownError) : nil);
                                                     }];
    } @catch (NSException *exception) {
        completion(TSBErrorFromException(exception, @"Shutting down"));
    }
}

- (NSDictionary *)installedAppsWithError:(NSError **)error {
    if (!TSBRequireObjectResponds(_simDevice, @[ @"installedAppsWithError:" ], @"SimDevice", error)) {
        return nil;
    }
    @try {
        NSError *underlying = nil;
        NSDictionary *apps = [(id<TSBSimDevice>)_simDevice installedAppsWithError:&underlying];
        if (![apps isKindOfClass:NSDictionary.class]) {
            if (error) *error = TSBMakeError(TSBErrorOperationFailed, underlying.localizedDescription ?: @"Could not list installed apps.", underlying);
            return nil;
        }
        return apps;
    } @catch (NSException *exception) {
        if (error) *error = TSBErrorFromException(exception, @"Listing apps");
        return nil;
    }
}

- (BOOL)setCADebugOption:(NSString *)option enabled:(BOOL)enabled error:(NSError **)error {
    if (!TSBRequireObjectResponds(_simDevice, @[ @"setCADebugOption:enabled:" ], @"SimDevice", error)) {
        return NO;
    }
    // QuartzCore's CADebugOption indices (opaque layers, copied images, subpixels, offscreen).
    NSNumber *identifier = @{
        @"debug_color_blended": @2,
        @"debug_color_copies": @1,
        @"debug_color_misaligned": @14,
        @"debug_color_offscreen": @17,
    }[option];
    if (!identifier) {
        if (error) *error = TSBMakeError(TSBErrorOperationFailed, @"Unknown Core Animation debug overlay.", nil);
        return NO;
    }
    @try {
        [(id<TSBSimDevice>)_simDevice setCADebugOption:identifier.unsignedIntValue enabled:enabled];
        return YES;
    } @catch (NSException *exception) {
        if (error) *error = TSBErrorFromException(exception, @"Setting a Core Animation debug overlay");
        return NO;
    }
}

- (BOOL)simulateMemoryWarningWithError:(NSError **)error {
    id<TSBSimDevice> device = _simDevice;
    @try {
        if ([device respondsToSelector:@selector(simulateMemoryWarningWithError:)]) {
            NSError *underlying = nil;
            if ([device simulateMemoryWarningWithError:&underlying]) return YES;
            if (error) *error = TSBMakeError(TSBErrorOperationFailed, underlying.localizedDescription ?: @"Could not simulate a memory warning.", underlying);
            return NO;
        }
        if (!TSBRequireObjectResponds(device, @[ @"simulateMemoryWarning" ], @"SimDevice", error)) {
            return NO;
        }
        [device simulateMemoryWarning];
        return YES;
    } @catch (NSException *exception) {
        if (error) *error = TSBErrorFromException(exception, @"Simulating a memory warning");
        return NO;
    }
}

@end

// MARK: - TSBDeviceSet

@implementation TSBDeviceSet {
    id _simDeviceSet;
    dispatch_queue_t _queue;
    // Guarded by _queue.
    void (^_handler)(void);
    BOOL _observing;
    unsigned long long _setRegistration;
    NSMutableDictionary<NSString *, NSArray *> *_deviceRegistrations;  // udid -> [SimDevice, @(registration)]
}

+ (instancetype)defaultSetWithDeveloperDirectory:(NSString *)developerDirectory error:(NSError **)error {
    return [self openSetAtPath:nil developerDirectory:developerDirectory error:error];
}

+ (instancetype)deviceSetAtPath:(NSString *)path developerDirectory:(NSString *)developerDirectory error:(NSError **)error {
    return [self openSetAtPath:path developerDirectory:developerDirectory error:error];
}

+ (instancetype)openSetAtPath:(nullable NSString *)path developerDirectory:(NSString *)developerDirectory error:(NSError **)error {
    if (!TSBLoadFrameworks(developerDirectory, error)) {
        return nil;
    }
    Class contextClass = NSClassFromString(@"SimServiceContext");
    if (![contextClass respondsToSelector:@selector(sharedServiceContextForDeveloperDir:error:)]) {
        if (error) *error = TSBMakeError(TSBErrorAPIMismatch, @"CoreSimulator's SimServiceContext is missing or changed.", nil);
        return nil;
    }
    NSString *setSelector = path ? @"deviceSetWithPath:error:" : @"defaultDeviceSetWithError:";
    if (!TSBRequireInstanceMethods(@"SimServiceContext", @[ setSelector ], error) ||
        !TSBRequireInstanceMethods(@"SimDeviceSet", @[ @"devices", @"registerNotificationHandlerOnQueue:handler:", @"unregisterNotificationHandler:error:" ], error) ||
        !TSBRequireInstanceMethods(@"SimDevice", @[ @"UDID", @"name", @"state", @"deviceType", @"runtime" ], error)) {
        return nil;
    }
    @try {
        NSError *underlying = nil;
        id context = [(Class<TSBSimServiceContextClass>)contextClass sharedServiceContextForDeveloperDir:developerDirectory error:&underlying];
        if (!context) {
            if (error) *error = TSBMakeError(TSBErrorFrameworkUnavailable, underlying.localizedDescription ?: @"CoreSimulator did not start.", underlying);
            return nil;
        }
        id<TSBSimServiceContext> serviceContext = context;
        id set = path ? [serviceContext deviceSetWithPath:path error:&underlying] : [serviceContext defaultDeviceSetWithError:&underlying];
        if (!set) {
            NSString *description = path ? [NSString stringWithFormat:@"CoreSimulator could not open the device set at %@.", path] : @"CoreSimulator has no default device set.";
            if (error) *error = TSBMakeError(TSBErrorFrameworkUnavailable, underlying.localizedDescription ?: description, underlying);
            return nil;
        }
        return [[self alloc] initWithSimDeviceSet:set];
    } @catch (NSException *exception) {
        if (error) *error = TSBErrorFromException(exception, @"Opening the simulator device set");
        return nil;
    }
}

- (instancetype)initWithSimDeviceSet:(id)set {
    self = [super init];
    if (!self) return nil;
    _simDeviceSet = set;
    _queue = dispatch_queue_create("dev.tether.simulator.device-set", DISPATCH_QUEUE_SERIAL);
    _deviceRegistrations = [NSMutableDictionary dictionary];
    return self;
}

- (void)dealloc {
    [self stopObservingOnQueue];
}

- (NSArray *)simDevices {
    @try {
        NSArray *devices = [(id<TSBSimDeviceSet>)_simDeviceSet devices];
        return [devices isKindOfClass:NSArray.class] ? devices : @[];
    } @catch (NSException *exception) {
        return @[];
    }
}

- (NSArray<TSBDeviceInfo *> *)deviceInfos {
    NSMutableArray *infos = [NSMutableArray array];
    for (id device in [self simDevices]) {
        [infos addObject:[[TSBDeviceInfo alloc] initWithSimDevice:device]];
    }
    return infos;
}

- (TSBDevice *)deviceWithUDID:(NSString *)udid {
    for (id device in [self simDevices]) {
        @try {
            if ([[((id<TSBSimDevice>)device).UDID UUIDString] caseInsensitiveCompare:udid] == NSOrderedSame) {
                return [[TSBDevice alloc] initWithSimDevice:device];
            }
        } @catch (NSException *exception) {
            continue;
        }
    }
    return nil;
}

- (BOOL)startObservingWithHandler:(void (^)(void))handler error:(NSError **)error {
    __block NSError *registrationError = nil;
    dispatch_sync(_queue, ^{
        [self stopObservingOnQueue];
        self->_handler = [handler copy];
        __weak TSBDeviceSet *weakSelf = self;
        @try {
            self->_setRegistration = [(id<TSBSimDeviceSet>)self->_simDeviceSet registerNotificationHandlerOnQueue:self->_queue
                                                                                                         handler:^(NSDictionary *notification) {
                                                                                                             [weakSelf handleNotification:notification fromDevice:nil];
                                                                                                         }];
            self->_observing = YES;
            [self syncDeviceRegistrations];
        } @catch (NSException *exception) {
            registrationError = TSBErrorFromException(exception, @"Registering for device notifications");
            self->_handler = nil;
        }
    });
    if (registrationError && error) *error = registrationError;
    return registrationError == nil;
}

- (void)stopObserving {
    dispatch_sync(_queue, ^{
        [self stopObservingOnQueue];
    });
}

- (void)stopObservingOnQueue {
    if (!_observing) return;
    _observing = NO;
    _handler = nil;
    @try {
        [(id<TSBSimDeviceSet>)_simDeviceSet unregisterNotificationHandler:_setRegistration error:NULL];
    } @catch (NSException *exception) {
    }
    for (NSArray *entry in _deviceRegistrations.allValues) {
        @try {
            [(id<TSBSimDevice>)entry[0] unregisterNotificationHandler:[entry[1] unsignedLongLongValue] error:NULL];
        } @catch (NSException *exception) {
        }
    }
    [_deviceRegistrations removeAllObjects];
}

// Device state changes arrive on each SimDevice, additions and removals on the set, so the bridge
// keeps one registration per device in step with the set.
- (void)syncDeviceRegistrations {
    if (!_observing) return;
    NSMutableSet<NSString *> *present = [NSMutableSet set];
    __weak TSBDeviceSet *weakSelf = self;
    for (id device in [self simDevices]) {
        NSString *udid = nil;
        @try {
            udid = [((id<TSBSimDevice>)device).UDID UUIDString];
        } @catch (NSException *exception) {
            continue;
        }
        if (!udid) continue;
        [present addObject:udid];
        if (_deviceRegistrations[udid] || ![device respondsToSelector:@selector(registerNotificationHandlerOnQueue:handler:)]) continue;
        @try {
            unsigned long long registration = [(id<TSBSimDevice>)device registerNotificationHandlerOnQueue:_queue
                                                                                                    handler:^(NSDictionary *notification) {
                                                                                                        [weakSelf handleNotification:notification fromDevice:udid];
                                                                                                    }];
            _deviceRegistrations[udid] = @[ device, @(registration) ];
        } @catch (NSException *exception) {
        }
    }
    for (NSString *udid in _deviceRegistrations.allKeys) {
        if ([present containsObject:udid]) continue;
        NSArray *entry = _deviceRegistrations[udid];
        @try {
            [(id<TSBSimDevice>)entry[0] unregisterNotificationHandler:[entry[1] unsignedLongLongValue] error:NULL];
        } @catch (NSException *exception) {
        }
        [_deviceRegistrations removeObjectForKey:udid];
    }
}

- (void)handleNotification:(NSDictionary *)notification fromDevice:(NSString *)udid {
    if (TSBDebugLogging()) {
        NSLog(@"[tether-sim] notification from %@: %@", udid ?: @"device set", notification);
    }
    if (!_observing) return;
    if (!udid) {
        [self syncDeviceRegistrations];
    }
    void (^handler)(void) = _handler;
    if (handler) handler();
}

@end
