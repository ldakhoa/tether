// Portions adapted from idb (MIT, Copyright (c) Meta Platforms, Inc. and affiliates). See NOTICE.

#import "TSBPrivate.h"

#import <IOKit/IOCFSerialize.h>
#import <IOKit/IOCFUnserialize.h>
#import <dlfcn.h>
#import <mach/mach_time.h>
#import <malloc/malloc.h>
#import <objc/runtime.h>
#import <os/lock.h>
#import <xpc/xpc.h>

// Indigo is the message format SimulatorKit's HID client sends to the simulated device. The
// SimulatorKit builder functions allocate a message with malloc and fill it in. Offsets below were
// taken from the `sendWithMessage:` type encoding (the struct is packed to 4 bytes) and match
// facebook/idb's Indigo.h; see NOTICE.
enum {
    TSBIndigoInnerSizeOffset = 0x18,
    TSBIndigoEventTypeOffset = 0x1C,
    TSBIndigoPayloadOffset = 0x20,
    // Within a payload.
    TSBIndigoPayloadKindOffset = 0x00,
    TSBIndigoPayloadTimestampOffset = 0x04,
    TSBIndigoPayloadEventOffset = 0x10,
    // Within a touch event.
    TSBIndigoTouchField1Offset = 0x00,
    TSBIndigoTouchField2Offset = 0x04,
    TSBIndigoTouchXRatioOffset = 0x0C,
    TSBIndigoTouchYRatioOffset = 0x14,
    // A single-touch message carries the contact twice: two payloads of this stride.
    TSBIndigoTouchPayloadStride = 0x90,
    TSBIndigoTouchSize = 0x70,
};

static const uint32_t TSBIndigoTargetDigitizer = 0x32;
static const uint32_t TSBIndigoTargetHardware = 0x33;
static const uint8_t TSBIndigoEventTypeTouch = 2;
static const uint32_t TSBIndigoPayloadKindTouch = 0xB;

typedef void *(*TSBMessageForMouseNSEvent)(CGPoint *point, CGPoint *_Nullable secondPoint, uint32_t target, NSUInteger eventType, CGSize size, uint32_t edge);
typedef void *(*TSBMessageForKeyboardArbitrary)(int32_t usage, int32_t direction);
typedef void *(*TSBMessageForButton)(int32_t source, int32_t direction, int32_t target);
typedef void *(*TSBMessageForHIDArbitrary)(int32_t target, uint32_t page, uint32_t usage, int32_t operation);

typedef struct {
    TSBMessageForMouseNSEvent mouse;
    TSBMessageForKeyboardArbitrary keyboard;
    TSBMessageForButton button;
    TSBMessageForHIDArbitrary hidArbitrary;
} TSBIndigoBuilders;

static BOOL TSBResolveBuilders(TSBIndigoBuilders *builders, NSError **error) {
    void *handle = TSBSimulatorKitHandle();
    if (!handle) {
        if (error) *error = TSBMakeError(TSBErrorFrameworkUnavailable, @"SimulatorKit is not loaded.", nil);
        return NO;
    }
    builders->mouse = (TSBMessageForMouseNSEvent)dlsym(handle, "IndigoHIDMessageForMouseNSEvent");
    builders->keyboard = (TSBMessageForKeyboardArbitrary)dlsym(handle, "IndigoHIDMessageForKeyboardArbitrary");
    builders->button = (TSBMessageForButton)dlsym(handle, "IndigoHIDMessageForButton");
    builders->hidArbitrary = (TSBMessageForHIDArbitrary)dlsym(handle, "IndigoHIDMessageForHIDArbitrary");
    if (!builders->mouse || !builders->keyboard || !builders->button || !builders->hidArbitrary) {
        if (error) *error = TSBMakeError(TSBErrorAPIMismatch, @"SimulatorKit no longer exports the IndigoHIDMessageFor* functions Tether uses.", nil);
        return NO;
    }
    return YES;
}

static Class TSBLegacyHIDClientClass(void) {
    return NSClassFromString(@"SimulatorKit.SimDeviceLegacyHIDClient") ?: NSClassFromString(@"_TtC12SimulatorKit24SimDeviceLegacyHIDClient");
}


static inline void TSBWrite32(uint8_t *base, size_t offset, uint32_t value) { memcpy(base + offset, &value, sizeof value); }
static inline void TSBWrite64(uint8_t *base, size_t offset, uint64_t value) { memcpy(base + offset, &value, sizeof value); }
static inline void TSBWriteDouble(uint8_t *base, size_t offset, double value) { memcpy(base + offset, &value, sizeof value); }

// SimulatorKit has no single-touch builder, so take a valid contact from the mouse builder and
// wrap it as a single-touch message carrying the contact twice, as idb does.
static void *TSBBuildTouchMessage(TSBMessageForMouseNSEvent mouse, double x, double y, BOOL down) {
    CGPoint point = CGPointMake(x, y);
    // NSEventTypeLeftMouseDown = 1, NSEventTypeLeftMouseUp = 2. A unit size keeps the ratio as is.
    uint8_t *source = mouse(&point, NULL, TSBIndigoTargetDigitizer, down ? 1 : 2, CGSizeMake(1, 1), 0);
    if (!source) return NULL;
    if (malloc_size(source) < TSBIndigoPayloadOffset + TSBIndigoPayloadEventOffset + TSBIndigoTouchSize) {
        free(source);
        return NULL;
    }
    size_t size = TSBIndigoPayloadOffset + 2 * TSBIndigoTouchPayloadStride;
    uint8_t *message = calloc(1, size);
    if (!message) {
        free(source);
        return NULL;
    }
    TSBWrite32(message, TSBIndigoInnerSizeOffset, TSBIndigoTouchPayloadStride);
    message[TSBIndigoEventTypeOffset] = TSBIndigoEventTypeTouch;
    uint8_t *first = message + TSBIndigoPayloadOffset;
    TSBWrite32(first, TSBIndigoPayloadKindOffset, TSBIndigoPayloadKindTouch);
    TSBWrite64(first, TSBIndigoPayloadTimestampOffset, mach_absolute_time());
    memcpy(first + TSBIndigoPayloadEventOffset, source + TSBIndigoPayloadOffset + TSBIndigoPayloadEventOffset, TSBIndigoTouchSize);
    free(source);
    TSBWriteDouble(first + TSBIndigoPayloadEventOffset, TSBIndigoTouchXRatioOffset, x);
    TSBWriteDouble(first + TSBIndigoPayloadEventOffset, TSBIndigoTouchYRatioOffset, y);

    uint8_t *second = first + TSBIndigoTouchPayloadStride;
    memcpy(second, first, TSBIndigoTouchPayloadStride);
    TSBWrite32(second + TSBIndigoPayloadEventOffset, TSBIndigoTouchField1Offset, 1);
    TSBWrite32(second + TSBIndigoPayloadEventOffset, TSBIndigoTouchField2Offset, 2);
    return message;
}

// MARK: - dtuhidd

// From CoreSimulator 1155.4 (Xcode 27) the guest drops legacy Indigo keyboard and button input and
// is unreliable for touch; input goes to the guest's `dtuhidd` daemon instead, as plain XPC
// dictionaries. The wire format and connection recipe follow facebook/idb's DTUHID transport; see
// NOTICE.
static NSString *const TSBDTUHIDDigitizerService = @"com.apple.coredevice.feature.remote.hid.digitizer";
// dtuhidd routes by message type, not by feature, so every message goes over the digitizer
// connection; the feature identifier only labels it. Scroll events name the scroll feature, as
// CoreDevice's own client does.
static NSString *const TSBDTUHIDScrollFeature = @"com.apple.coredevice.feature.remote.hid.scroll";
static NSString *const TSBDTUHIDFirstCoreSimulatorVersion = @"1155.4";

typedef NS_ENUM(uint64_t, TSBDTUHIDContactEvent) {
    TSBDTUHIDContactStart = 0,
    TSBDTUHIDContactPosition = 1,
    TSBDTUHIDContactEnd = 2,
};

// HIDButtonState is 1-based: 0 is rejected by the daemon.
static uint64_t TSBDTUHIDState(BOOL down) { return down ? 1 : 2; }

static BOOL TSBPrefersDTUHID(void) {
    const char *forced = getenv("TETHER_SIM_HID");
    if (forced && strcmp(forced, "indigo") == 0) return NO;
    if (forced && strcmp(forced, "dtuhid") == 0) return YES;
    Class simDevice = NSClassFromString(@"SimDevice");
    NSString *version = simDevice ? [NSBundle bundleForClass:simDevice].infoDictionary[@"CFBundleVersion"] : nil;
    return version && [version compare:TSBDTUHIDFirstCoreSimulatorVersion options:NSNumericSearch] != NSOrderedAscending;
}

static xpc_object_t TSBDTUHIDMessageForFeature(const char *type, NSString *feature, BOOL barrier, xpc_object_t payload);

static xpc_object_t TSBDTUHIDMessage(const char *type, BOOL barrier, xpc_object_t payload) {
    return TSBDTUHIDMessageForFeature(type, TSBDTUHIDDigitizerService, barrier, payload);
}

static xpc_object_t TSBDTUHIDMessageForFeature(const char *type, NSString *feature, BOOL barrier, xpc_object_t payload) {
    xpc_object_t message = xpc_dictionary_create(NULL, NULL, 0);
    xpc_dictionary_set_string(message, "messageType", type);
    xpc_dictionary_set_bool(message, "isBarrier", barrier);
    xpc_dictionary_set_string(message, "featureIdentifier", feature.UTF8String);
    xpc_dictionary_set_value(message, "payload", payload);
    return message;
}

static xpc_object_t TSBDTUHIDKeyMessage(uint64_t usage, BOOL down, BOOL barrier) {
    xpc_object_t payload = xpc_dictionary_create(NULL, NULL, 0);
    xpc_dictionary_set_uint64(payload, "usageCode", usage);
    xpc_dictionary_set_uint64(payload, "state", TSBDTUHIDState(down));
    return TSBDTUHIDMessage("IndigoKeyboardButtonEvent", barrier, payload);
}

static xpc_object_t TSBDTUHIDButtonMessage(uint64_t page, uint64_t usage, BOOL down) {
    xpc_object_t payload = xpc_dictionary_create(NULL, NULL, 0);
    xpc_dictionary_set_uint64(payload, "usagePage", page);
    xpc_dictionary_set_uint64(payload, "usageCode", usage);
    xpc_dictionary_set_uint64(payload, "state", TSBDTUHIDState(down));
    return TSBDTUHIDMessage("IndigoButtonEvent", NO, payload);
}

// CoreDeviceUtilities' IndigoScrollEvent: `point` is the delta (y is the crown's axis), `phase`
// and `momentum` are 0 for a plain step, `target` 0 is the Digital Crown (1 is the Dial).
typedef NS_ENUM(uint64_t, TSBDTUHIDScrollTarget) {
    TSBDTUHIDScrollTargetDigitalCrown = 0,
};

static xpc_object_t TSBDTUHIDCrownMessage(double delta) {
    xpc_object_t point = xpc_dictionary_create(NULL, NULL, 0);
    xpc_dictionary_set_double(point, "x", 0);
    xpc_dictionary_set_double(point, "y", delta);
    xpc_dictionary_set_double(point, "z", 0);
    xpc_object_t payload = xpc_dictionary_create(NULL, NULL, 0);
    xpc_dictionary_set_value(payload, "point", point);
    xpc_dictionary_set_uint64(payload, "phase", 0);
    xpc_dictionary_set_uint64(payload, "momentum", 0);
    xpc_dictionary_set_uint64(payload, "target", TSBDTUHIDScrollTargetDigitalCrown);
    return TSBDTUHIDMessageForFeature("IndigoScrollEvent", TSBDTUHIDScrollFeature, NO, payload);
}

// Foldable sensor controls (hinge angle & orientation picker), as Xcode's V68 Device Hub plugin
// sends them: a vendor-defined report (usage page 0xFF61, usage 0x5B) whose data is a
// binary-serialized dictionary naming the control and its value.
static NSString *const TSBDTUHIDVendorDefinedFeature = @"com.apple.coredevice.feature.remote.hid.vendordefined";
static const uint64_t TSBHingeUsagePage = 0xFF61;
static const uint64_t TSBHingeUsage = 0x5B;

static xpc_object_t TSBDTUHIDVendorReportMessage(NSDictionary *report) {
    CFDataRef data = IOCFSerialize((__bridge CFTypeRef)report, kIOCFSerializeToBinary);
    if (!data) return nil;
    xpc_object_t payload = xpc_dictionary_create(NULL, NULL, 0);
    xpc_dictionary_set_uint64(payload, "usagePage", TSBHingeUsagePage);
    xpc_dictionary_set_uint64(payload, "usage", TSBHingeUsage);
    xpc_dictionary_set_uint64(payload, "version", 0);
    xpc_dictionary_set_data(payload, "data", CFDataGetBytePtr(data), (size_t)CFDataGetLength(data));
    CFRelease(data);
    return TSBDTUHIDMessageForFeature("IndigoVendorDefinedEvent", TSBDTUHIDVendorDefinedFeature, NO, payload);
}

static NSDictionary *TSBVendorMessageSummary(xpc_object_t message) {
    if (!message) return @{};
    xpc_object_t payload = xpc_dictionary_get_value(message, "payload");
    size_t length = 0;
    const void *bytes = xpc_dictionary_get_data(payload, "data", &length);
    id report = bytes ? CFBridgingRelease(IOCFUnserializeBinary(bytes, length, kCFAllocatorDefault, 0, NULL)) : nil;
    return @{
        @"messageType" : @(xpc_dictionary_get_string(message, "messageType") ?: ""),
        @"featureIdentifier" : @(xpc_dictionary_get_string(message, "featureIdentifier") ?: ""),
        @"usagePage" : @(xpc_dictionary_get_uint64(payload, "usagePage")),
        @"usage" : @(xpc_dictionary_get_uint64(payload, "usage")),
        @"version" : @(xpc_dictionary_get_uint64(payload, "version")),
        @"report" : report ?: @{},
    };
}

static NSDictionary *TSBHingeReport(double degrees) {
    return @{
        @"provider" : @"com.apple.Virtualization.VirtualMachines",
        @"source" : @"hinge-slider-control",
        @"type" : @"range",
        @"value" : @(degrees),
    };
}

static NSDictionary *TSBOrientationPickerReport(NSString *value) {
    return @{
        @"provider" : @"com.apple.Virtualization.VirtualMachines",
        @"source" : @"orientation-picker-control",
        @"type" : @"enum",
        @"value" : value ?: @"portrait",
    };
}

static xpc_object_t TSBDTUHIDHingeMessage(double degrees) {
    return TSBDTUHIDVendorReportMessage(TSBHingeReport(degrees));
}

static xpc_object_t TSBDTUHIDOrientationPickerMessage(NSString *value) {
    return TSBDTUHIDVendorReportMessage(TSBOrientationPickerReport(value));
}

NSDictionary<NSString *, id> *TSBHingeMessageSummary(double degrees) {
    return TSBVendorMessageSummary(TSBDTUHIDHingeMessage(MIN(MAX(degrees, 0), 180)));
}

NSDictionary<NSString *, id> *TSBOrientationPickerMessageSummary(NSString *value) {
    return TSBVendorMessageSummary(TSBDTUHIDOrientationPickerMessage(value));
}

static xpc_object_t TSBDTUHIDPoint(double x, double y) {
    xpc_object_t point = xpc_dictionary_create(NULL, NULL, 0);
    xpc_dictionary_set_double(point, "x", x);
    xpc_dictionary_set_double(point, "y", y);
    return point;
}

/// `target` is the screen the contacts are on: 0 for the device's main screen, else the screen's
/// ID. dtuhidd keeps one touchscreen per screen and drops a target it has none for.
/// dtuhidd tracks at most two contacts: `pointOne` and, while a second finger is down, `pointTwo`.
static xpc_object_t TSBDTUHIDTwoPointMessage(CGPoint one, CGPoint two, BOOL hasTwo, TSBDTUHIDContactEvent event, TSBDigitizerEdge edge, uint64_t target) {
    xpc_object_t payload = xpc_dictionary_create(NULL, NULL, 0);
    xpc_dictionary_set_value(payload, "pointOne", TSBDTUHIDPoint(one.x, one.y));
    if (hasTwo) xpc_dictionary_set_value(payload, "pointTwo", TSBDTUHIDPoint(two.x, two.y));
    xpc_dictionary_set_uint64(payload, "eventType", event);
    xpc_dictionary_set_uint64(payload, "edge", edge);
    xpc_dictionary_set_uint64(payload, "target", target);
    return TSBDTUHIDMessage("IndigoDigitizerEvent", NO, payload);
}

static xpc_object_t TSBDTUHIDTouchMessage(double x, double y, TSBDTUHIDContactEvent event, uint64_t target) {
    xpc_object_t point = TSBDTUHIDPoint(x, y);
    xpc_object_t payload = xpc_dictionary_create(NULL, NULL, 0);
    xpc_dictionary_set_value(payload, "pointOne", point);
    xpc_dictionary_set_uint64(payload, "eventType", event);
    xpc_dictionary_set_uint64(payload, "edge", 0);
    xpc_dictionary_set_uint64(payload, "target", target);
    return TSBDTUHIDMessage("IndigoDigitizerEvent", NO, payload);
}

typedef void *(*TSBEndpointFromMachPort)(mach_port_t port, uint64_t a, uint64_t b);
typedef void (*TSBEnableSim2Host)(xpc_connection_t connection);

/// An unresumed connection to a Mach service inside the simulator. The endpoint must be marked
/// simulator-to-host, or the service sees the peer but never a payload.
xpc_connection_t TSBConnectToGuestService(id simDevice, NSString *service, NSError **error) {
    TSBEndpointFromMachPort endpointFromPort = (TSBEndpointFromMachPort)dlsym(RTLD_DEFAULT, "xpc_endpoint_create_mach_port_4sim");
    TSBEnableSim2Host enableSim2Host = (TSBEnableSim2Host)dlsym(RTLD_DEFAULT, "xpc_connection_enable_sim2host_4sim");
    if (!endpointFromPort || !enableSim2Host) {
        if (error) *error = TSBMakeError(TSBErrorAPIMismatch, @"libxpc no longer exports the simulator endpoint functions.", nil);
        return nil;
    }
    if (!TSBRequireObjectResponds(simDevice, @[ @"lookup:error:" ], @"SimDevice", error)) return nil;
    NSError *lookupError = nil;
    mach_port_t port = MACH_PORT_NULL;
    @try {
        port = [(id<TSBSimDevice>)simDevice lookup:service error:&lookupError];
    } @catch (NSException *exception) {
        if (error) *error = TSBErrorFromException(exception, @"Looking up the simulator's HID service");
        return nil;
    }
    if (port == MACH_PORT_NULL) {
        if (error) *error = TSBMakeError(TSBErrorOperationFailed, lookupError.localizedDescription ?: @"The simulator has no HID service.", lookupError);
        return nil;
    }
    // Both create functions return +1; the endpoint takes over the looked-up send right.
    xpc_object_t endpoint = (__bridge_transfer xpc_object_t)endpointFromPort(port, 0, 0);
    if (!endpoint) {
        if (error) *error = TSBMakeError(TSBErrorOperationFailed, @"Could not create an endpoint for the simulator's HID service.", nil);
        return nil;
    }
    xpc_connection_t connection = xpc_connection_create_from_endpoint((xpc_endpoint_t)endpoint);
    if (!connection) {
        if (error) *error = TSBMakeError(TSBErrorOperationFailed, @"Could not connect to the simulator's HID service.", nil);
        return nil;
    }
    enableSim2Host(connection);
    return connection;
}

// MARK: - Input hold

@implementation TSBInputHold {
    NSMutableSet<NSNumber *> *_heldKeys;
}

- (instancetype)init {
    self = [super init];
    if (self) _heldKeys = [NSMutableSet set];
    return self;
}

- (void)noteKey:(uint64_t)key down:(BOOL)down {
    if (down) {
        [_heldKeys addObject:@(key)];
    } else {
        [_heldKeys removeObject:@(key)];
    }
}

- (void)pin {
    _pinned = YES;
}

- (void)forgetHeldInput {
    _contactDown = NO;
    [_heldKeys removeAllObjects];
}

- (BOOL)canRelease {
    return !_pinned && !_contactDown && _heldKeys.count == 0;
}

@end

// MARK: - Input pacing

// Nothing tells the host when the guest has announced the devices. On an iOS 27.0 simulator the
// trackpad, the last of them, was there 30 to 95 ms after asking for a connection, usually after
// 45 ms, and no later on a busy Mac; opening the connection takes 10 to 15 ms of that. The devices
// of a released connection go sooner than this after the release, so they need no wait of their own.
static const NSTimeInterval TSBPointerSettleInterval = 0.1;
// A live drag this old starts to catch up, by this share of the time it moves. iOS takes a finger
// that stays half a second for a long press, so no part of that may go missing.
static const NSTimeInterval TSBCatchUpAfter = 0.5;
static const double TSBCatchUpRate = 0.1;
// Between two taps only this much of the time the finger was lifted has to be kept. A longer gap
// between two frames of a drag is a finger at rest: how long it stays down can matter to the app,
// so nothing more of that is made up.
static const NSTimeInterval TSBFingerRest = 0.05;

NSTimeInterval TSBInputSettleInterval(NSString *platformIdentifier, NSString *runtimeVersion) {
    // From iOS 27 on, dtuhidd adds a trackpad to every connection's devices.
    BOOL phone = [platformIdentifier isEqualToString:@"com.apple.platform.iphonesimulator"];
    return phone && runtimeVersion.integerValue >= 27 ? TSBPointerSettleInterval : 0;
}

void TSBDispatchPrecisely(NSTimeInterval delay, dispatch_queue_t queue, dispatch_block_t block) {
    dispatch_source_t timer = dispatch_source_create(DISPATCH_SOURCE_TYPE_TIMER, 0, DISPATCH_TIMER_STRICT, queue);
    dispatch_time_t start = dispatch_time(DISPATCH_TIME_NOW, (int64_t)(MAX(0, delay) * NSEC_PER_SEC));
    dispatch_source_set_timer(timer, start, DISPATCH_TIME_FOREVER, 0);
    // The handler keeps the timer until it has fired; cancelling releases both.
    dispatch_source_set_event_handler(timer, ^{
        dispatch_source_cancel(timer);
        block();
    });
    dispatch_resume(timer);
}

@implementation TSBInputPacer {
    NSTimeInterval _settleInterval;
    NSTimeInterval _settled;    // when a finger may land
    NSTimeInterval _landed;     // when the live contact in progress arrived
    NSTimeInterval _lastFrame;  // when its latest frame arrived
    NSTimeInterval _lag;        // how far that frame went out behind its time
}

- (instancetype)initWithSettleInterval:(NSTimeInterval)settleInterval {
    self = [super init];
    if (self) _settleInterval = settleInterval;
    return self;
}

- (void)connectionOpenedAt:(NSTimeInterval)now {
    if (_settleInterval > 0) _settled = now + _settleInterval;
}

- (NSTimeInterval)dueForInputAt:(NSTimeInterval)arrival landing:(BOOL)landing after:(NSTimeInterval)lastDue {
    return MAX(MAX(arrival, lastDue), landing ? _settled : 0);
}

- (NSTimeInterval)dueForLiveFrameAt:(NSTimeInterval)arrival landing:(BOOL)landing after:(NSTimeInterval)lastDue {
    NSTimeInterval gap = arrival - _lastFrame;
    NSTimeInterval caughtUp = 0;
    if (landing) {
        caughtUp = MAX(0, gap - TSBFingerRest);
        _landed = arrival;
    } else if (arrival - _landed > TSBCatchUpAfter) {
        caughtUp = TSBCatchUpRate * MIN(gap, TSBFingerRest);
    }
    NSTimeInterval due = MAX([self dueForInputAt:arrival landing:landing after:lastDue], arrival + MAX(0, _lag - caughtUp));
    _lastFrame = arrival;
    _lag = due - arrival;
    return due;
}

@end

/// Input that waits for its time. The message is built when it is sent, so the contact state it
/// reads is that of the moment.
@interface TSBQueuedInput : NSObject
@property (nonatomic) NSTimeInterval due;
@property (nonatomic, copy) xpc_object_t _Nullable (^build)(void);
@property (nonatomic, copy, nullable) void (^completion)(NSError *_Nullable);
@end

@implementation TSBQueuedInput
@end

static NSTimeInterval TSBNow(void) { return clock_gettime_nsec_np(CLOCK_UPTIME_RAW) / (double)NSEC_PER_SEC; }

// MARK: - Client

// Releasing the dtuhidd connection when input goes quiet. dtuhidd gives every connected client its
// own virtual HID services and queues a client's events until backboardd has opened them. While
// this client stayed connected, another client's session took about 200 ms to start (on an
// iOS 27.0 simulator); another tool that sends a quick tap and disconnects within that time has
// its services cancelled before they are opened, and its events are dropped without an error.
// Holding the connection only while input flows leaves the simulator to other clients between
// Tether's actions.
static const NSTimeInterval TSBDefaultIdleReleaseInterval = 1.0;

static uint64_t TSBHeldKey(uint64_t page, uint64_t usage) { return (page << 32) | usage; }

@implementation TSBHIDClient {
    dispatch_queue_t _queue;      // serializes every send, so input keeps its call order
    os_unfair_lock _lock;
    BOOL _invalidated;            // guarded by _lock

    // dtuhidd
    BOOL _usesDTUHID;             // set once in init
    id _simDevice;                // to connect again after an idle release
    xpc_connection_t _connection; // on _queue; nil while released
    dispatch_queue_t _xpcQueue;
    TSBInputHold *_hold;          // on _queue
    TSBDigitizerEdge _contactEdge; // on _queue
    BOOL _sentSinceDrain;         // on _queue
    NSUInteger _sendGeneration;   // on _queue: bumped by every send, so a stale release timer stands down
    TSBInputPacer *_pacer;        // on _queue
    NSMutableArray<TSBQueuedInput *> *_waiting; // on _queue: input whose time has not come, in order

    // Legacy Indigo
    TSBIndigoBuilders _builders;
    id _legacyClient;             // guarded by _lock
    dispatch_queue_t _ackQueue;
    dispatch_group_t _pending;    // messages handed over but not yet acknowledged
    NSError *_deliveryFailure;    // guarded by _lock: first failed acknowledgement since the last send
}

- (instancetype)initWithDevice:(TSBDevice *)device error:(NSError **)error {
    self = [super init];
    if (!self) return nil;
    _queue = dispatch_queue_create("dev.tether.simulator.hid", dispatch_queue_attr_make_with_qos_class(DISPATCH_QUEUE_SERIAL, QOS_CLASS_USER_INTERACTIVE, 0));
    _lock = OS_UNFAIR_LOCK_INIT;
    _hold = [[TSBInputHold alloc] init];
    _idleReleaseInterval = TSBDefaultIdleReleaseInterval;

    if (TSBPrefersDTUHID()) {
        NSError *dtuhidError = nil;
        _xpcQueue = dispatch_queue_create("dev.tether.simulator.dtuhid", DISPATCH_QUEUE_SERIAL);
        xpc_connection_t connection = [self openDTUHID:device.simDevice attempts:3 settle:YES error:&dtuhidError];
        if (connection) {
            _usesDTUHID = YES;
            _simDevice = device.simDevice;
            _connection = connection;
            TSBDeviceInfo *info = [device info];
            _pacer = [[TSBInputPacer alloc] initWithSettleInterval:TSBInputSettleInterval(info.runtimePlatformIdentifier, info.runtimeVersion)];
            _waiting = [NSMutableArray array];
            _transportName = @"dtuhid";
            // Opening a session proves input works; nothing needs the connection until input is sent.
            dispatch_async(_queue, ^{
                [self scheduleIdleRelease];
            });
            return self;
        }
        // Legacy input is dropped on these guests, so falling back would fail silently.
        if (error) *error = dtuhidError;
        return nil;
    }
    if (![self connectLegacy:device error:error]) return nil;
    _transportName = @"indigo";
    return self;
}

// MARK: dtuhidd connection

/// A resumed connection to dtuhidd that has answered, or nil. `settle` waits a moment after the
/// first answer, for a daemon that has just started; a daemon that already serves the simulator
/// keeps what is sent before it has opened the new session's devices and delivers it then.
- (nullable xpc_connection_t)openDTUHID:(id)simDevice attempts:(int)attempts settle:(BOOL)settle error:(NSError **)error {
    // dtuhidd is launched on demand and can be briefly throttled by launchd right after a boot, when
    // the lookup still succeeds but nothing answers; a short retry rides that out.
    NSError *lastError = nil;
    for (int attempt = 0; attempt < attempts; attempt++) {
        if (attempt > 0) [NSThread sleepForTimeInterval:2];
        xpc_connection_t connection = TSBConnectToGuestService(simDevice, TSBDTUHIDDigitizerService, &lastError);
        if (!connection) {
            if (lastError.code == TSBErrorAPIMismatch) break;
            continue;
        }
        __weak TSBHIDClient *weakSelf = self;
        __unsafe_unretained xpc_connection_t handled = connection;  // compared, never used
        xpc_connection_set_target_queue(connection, _xpcQueue);
        xpc_connection_set_event_handler(connection, ^(xpc_object_t event) {
            // dtuhidd forgets an in-progress contact when the connection drops; XPC reconnects on the
            // next send, which must then start a new contact.
            if (event == XPC_ERROR_CONNECTION_INTERRUPTED) [weakSelf connectionInterrupted:(__bridge void *)handled];
        });
        xpc_connection_resume(connection);
        if ([self confirmLiveness:connection error:&lastError]) {
            // The first reply means the daemon activated; give it time to open its device too.
            if (settle) [NSThread sleepForTimeInterval:0.2];
            return connection;
        }
        xpc_connection_cancel(connection);
    }
    if (error) {
        *error = TSBMakeError(lastError.code == TSBErrorAPIMismatch ? TSBErrorAPIMismatch : TSBErrorOperationFailed,
                              [NSString stringWithFormat:@"The simulator's input service (dtuhidd) did not respond: %@", lastError.localizedDescription ?: @"no reply"],
                              lastError);
    }
    return nil;
}

/// A connection is built even when no daemon can run behind it, and one-way sends report nothing,
/// so a reply to a barrier (usage 0: "no key") is the only proof input will arrive.
- (BOOL)confirmLiveness:(xpc_connection_t)connection error:(NSError **)error {
    dispatch_semaphore_t answered = dispatch_semaphore_create(0);
    __block NSString *failure = nil;
    xpc_connection_send_message_with_reply(connection, TSBDTUHIDKeyMessage(0, NO, YES), _xpcQueue, ^(xpc_object_t reply) {
        if (xpc_get_type(reply) == XPC_TYPE_ERROR) {
            const char *description = xpc_dictionary_get_string(reply, XPC_ERROR_KEY_DESCRIPTION);
            failure = description ? @(description) : @"XPC error";
        }
        dispatch_semaphore_signal(answered);
    });
    if (dispatch_semaphore_wait(answered, dispatch_time(DISPATCH_TIME_NOW, 4 * NSEC_PER_SEC)) != 0) {
        if (error) *error = TSBMakeError(TSBErrorTimedOut, @"no reply within 4 seconds", nil);
        return NO;
    }
    if (failure) {
        if (error) *error = TSBMakeError(TSBErrorOperationFailed, failure, nil);
        return NO;
    }
    return YES;
}

- (void)connectionInterrupted:(void *)connection {
    dispatch_async(_queue, ^{
        if ((__bridge void *)self->_connection != connection) return;
        [self->_hold forgetHeldInput];
        self->_contactEdge = TSBDigitizerEdgeNone;
    });
}

// MARK: Idle release

/// On _queue, after every send: release the connection once no input has followed for the idle
/// interval, unless something is still held down.
- (void)scheduleIdleRelease {
    NSUInteger generation = ++_sendGeneration;
    NSTimeInterval interval = self.idleReleaseInterval;
    if (interval <= 0) return;
    __weak TSBHIDClient *weakSelf = self;
    dispatch_after(dispatch_time(DISPATCH_TIME_NOW, (int64_t)(interval * NSEC_PER_SEC)), _queue, ^{
        [weakSelf releaseIfIdleSince:generation];
    });
}

- (void)releaseIfIdleSince:(NSUInteger)generation {
    if (generation != _sendGeneration || !_connection || !_hold.canRelease || _waiting.count > 0 || [self isInvalidated]) return;
    if (_sentSinceDrain) {
        // The last message went out an idle interval ago and has long been handled; the barrier
        // only makes sure nothing is still queued in this process.
        dispatch_semaphore_t flushed = dispatch_semaphore_create(0);
        xpc_connection_send_barrier(_connection, ^{
            dispatch_semaphore_signal(flushed);
        });
        dispatch_semaphore_wait(flushed, dispatch_time(DISPATCH_TIME_NOW, NSEC_PER_SEC));
        _sentSinceDrain = NO;
    }
    xpc_connection_cancel(_connection);
    _connection = nil;
}

- (void)prepareForInput {
    if (!_usesDTUHID) return;
    dispatch_async(_queue, ^{
        if ([self isInvalidated]) return;
        // One attempt: the input that follows tries again and reports the failure.
        if ([self openIfReleasedWithAttempts:1 error:NULL]) [self scheduleIdleRelease];
    });
}

/// On _queue: opens the connection again when an idle release closed it.
- (BOOL)openIfReleasedWithAttempts:(int)attempts error:(NSError **)error {
    if (_connection) return YES;
    _connection = [self openDTUHID:_simDevice attempts:attempts settle:NO error:error];
    if (!_connection) return NO;
    [_pacer connectionOpenedAt:TSBNow()];
    return YES;
}

- (BOOL)holdsInputConnection {
    __block BOOL holds = NO;
    dispatch_sync(_queue, ^{
        holds = self->_connection != nil;
    });
    return holds;
}

// MARK: Legacy connection

- (BOOL)connectLegacy:(TSBDevice *)device error:(NSError **)error {
    if (!TSBResolveBuilders(&_builders, error)) return NO;
    Class cls = TSBLegacyHIDClientClass();
    if (!cls) {
        if (error) *error = TSBMakeError(TSBErrorAPIMismatch, @"SimulatorKit's SimDeviceLegacyHIDClient is missing.", nil);
        return NO;
    }
    SEL initSelector = @selector(initWithDevice:error:);
    SEL sendSelector = @selector(sendWithMessage:freeWhenDone:completionQueue:completion:);
    Method sendMethod = class_getInstanceMethod(cls, sendSelector);
    if (![cls instancesRespondToSelector:initSelector] || !sendMethod || method_getNumberOfArguments(sendMethod) != 6) {
        if (error) *error = TSBMakeError(TSBErrorAPIMismatch, @"SimDeviceLegacyHIDClient changed its interface.", nil);
        return NO;
    }
    @try {
        NSError *underlying = nil;
        id client = [(id<TSBLegacyHIDClient>)[cls alloc] initWithDevice:device.simDevice error:&underlying];
        if (!client) {
            if (error) *error = TSBMakeError(TSBErrorOperationFailed, underlying.localizedDescription ?: @"Could not connect to the simulator's HID service.", underlying);
            return NO;
        }
        _legacyClient = client;
    } @catch (NSException *exception) {
        if (error) *error = TSBErrorFromException(exception, @"Connecting to the simulator's HID service");
        return NO;
    }
    _ackQueue = dispatch_queue_create("dev.tether.simulator.hid-ack", DISPATCH_QUEUE_SERIAL);
    _pending = dispatch_group_create();
    return YES;
}

// MARK: Lifecycle

- (void)invalidate {
    dispatch_sync(_queue, ^{
        os_unfair_lock_lock(&self->_lock);
        BOOL already = self->_invalidated;
        self->_invalidated = YES;
        id legacy = self->_legacyClient;
        self->_legacyClient = nil;
        os_unfair_lock_unlock(&self->_lock);
        if (already) return;

        // Input sent before invalidating must still arrive: tearing the connection down drops what it
        // has not delivered. Every wait is bounded so a stalled simulator cannot hang the caller.
        while (self->_waiting.count > 0) {
            [NSThread sleepForTimeInterval:MAX(0, self->_waiting.firstObject.due - TSBNow())];
            [self sendDueInput];
        }
        if (self->_connection) {
            if (self->_sentSinceDrain) {
                dispatch_semaphore_t flushed = dispatch_semaphore_create(0);
                xpc_connection_send_barrier(self->_connection, ^{
                    dispatch_semaphore_signal(flushed);
                });
                dispatch_semaphore_wait(flushed, dispatch_time(DISPATCH_TIME_NOW, NSEC_PER_SEC));
                // The barrier means sent, not consumed; dtuhidd needs a moment to dispatch.
                [NSThread sleepForTimeInterval:0.08];
            }
            xpc_connection_cancel(self->_connection);
            self->_connection = nil;
        }
        if (legacy) {
            dispatch_group_wait(self->_pending, dispatch_time(DISPATCH_TIME_NOW, 2 * NSEC_PER_SEC));
        }
    });
}

- (void)dealloc {
    if (_connection) xpc_connection_cancel(_connection);
}

// MARK: Sending

- (BOOL)isInvalidated {
    os_unfair_lock_lock(&_lock);
    BOOL invalidated = _invalidated;
    os_unfair_lock_unlock(&_lock);
    return invalidated;
}

static NSError *TSBInvalidatedError(void) {
    return TSBMakeError(TSBErrorInvalidated, @"The HID connection was closed.", nil);
}

/// Sends one dtuhidd message built on the send queue, where per-contact state is updated, so the
/// state and the order on the wire always agree. A nil message means nothing needs sending.
/// The connection is opened again first when an idle release closed it; nothing is sent when that
/// fails, so a caller can retry without input arriving twice.
- (void)enqueueDTUHID:(xpc_object_t _Nullable (^)(void))build completion:(void (^)(NSError *))completion {
    [self enqueueDTUHID:build landing:NO live:NO completion:completion];
}

/// `landing` is the first frame of a contact, which waits until the devices of a connection that
/// was just opened have settled. What is sent meanwhile lines up behind it instead of blocking the
/// queue, so each `live` frame keeps the time it arrived at.
- (void)enqueueDTUHID:(xpc_object_t _Nullable (^)(void))build landing:(BOOL)landing live:(BOOL)live completion:(void (^)(NSError *))completion {
    NSTimeInterval arrival = TSBNow();
    dispatch_async(_queue, ^{
        if ([self isInvalidated]) {
            completion(TSBInvalidatedError());
            return;
        }
        NSError *error = nil;
        if (![self openIfReleasedWithAttempts:3 error:&error]) {
            completion(error);
            return;
        }
        NSTimeInterval lastDue = self->_waiting.lastObject.due;
        TSBQueuedInput *input = [[TSBQueuedInput alloc] init];
        input.build = build;
        input.due = live ? [self->_pacer dueForLiveFrameAt:arrival landing:landing after:lastDue]
                         : [self->_pacer dueForInputAt:arrival landing:landing after:lastDue];
        BOOL waits = self->_waiting.count > 0 || input.due > TSBNow();
        if (live && waits) {
            completion(nil);
        } else {
            input.completion = completion;
        }
        [self->_waiting addObject:input];
        if (!waits) {
            [self sendDueInput];
        } else if (self->_waiting.count == 1) {
            [self sendDueInputLater];
        }
    });
}

/// On _queue: sends what has come due, in order.
- (void)sendDueInput {
    while (_waiting.count > 0 && _waiting.firstObject.due <= TSBNow()) {
        TSBQueuedInput *input = _waiting.firstObject;
        [_waiting removeObjectAtIndex:0];
        xpc_object_t message = input.build();
        if (message) {
            xpc_connection_send_message(_connection, message);
            _sentSinceDrain = YES;
        }
        [self scheduleIdleRelease];
        if (input.completion) input.completion(nil);
    }
}

- (void)sendDueInputLater {
    TSBDispatchPrecisely(_waiting.firstObject.due - TSBNow(), _queue, ^{
        [self sendDueInput];
        if (self->_waiting.count > 0) [self sendDueInputLater];
    });
}

// Hands a malloc'd message to the legacy client in call order. `completion` runs once the client has
// it; waiting for the device's acknowledgement would turn into hold time on the device (a key
// would start repeating), so a failed acknowledgement is reported on the next send instead.
- (void)enqueueLegacy:(void *(^)(void))build completion:(void (^)(NSError *))completion {
    dispatch_async(_queue, ^{
        os_unfair_lock_lock(&self->_lock);
        id client = self->_legacyClient;
        NSError *failure = self->_deliveryFailure;
        self->_deliveryFailure = nil;
        os_unfair_lock_unlock(&self->_lock);
        if (!client) {
            completion(TSBInvalidatedError());
            return;
        }
        if (failure) {
            completion(failure);
            return;
        }
        void *message = build();
        if (!message) {
            completion(TSBMakeError(TSBErrorOperationFailed, @"SimulatorKit could not build the HID message.", nil));
            return;
        }
        dispatch_group_t pending = self->_pending;
        dispatch_group_enter(pending);
        @try {
            [(id<TSBLegacyHIDClient>)client sendWithMessage:message
                                               freeWhenDone:YES
                                            completionQueue:self->_ackQueue
                                                 completion:^(NSError *ackError) {
                                                     dispatch_group_leave(pending);
                                                     if (!ackError) return;
                                                     os_unfair_lock_lock(&self->_lock);
                                                     if (!self->_deliveryFailure) {
                                                         self->_deliveryFailure = TSBMakeError(TSBErrorOperationFailed, ackError.localizedDescription ?: @"The simulator rejected an input event.", ackError);
                                                     }
                                                     os_unfair_lock_unlock(&self->_lock);
                                                 }];
            completion(nil);
        } @catch (NSException *exception) {
            dispatch_group_leave(pending);
            completion(TSBErrorFromException(exception, @"Sending an input event"));
        }
    });
}

- (void)sendTouchAtX:(double)x y:(double)y phase:(TSBTouchPhase)phase completion:(void (^)(NSError *))completion {
    if (_usesDTUHID) {
        [self enqueueDTUHID:^xpc_object_t {
            TSBDTUHIDContactEvent event;
            switch (phase) {
                case TSBTouchPhaseBegan:
                case TSBTouchPhaseMoved:
                    // A move with no contact down (or after an interruption) starts a new one.
                    event = self->_hold.contactDown ? TSBDTUHIDContactPosition : TSBDTUHIDContactStart;
                    self->_hold.contactDown = YES;
                    break;
                case TSBTouchPhaseEnded:
                    if (!self->_hold.contactDown) return nil;
                    event = TSBDTUHIDContactEnd;
                    self->_hold.contactDown = NO;
                    break;
            }
            return TSBDTUHIDTouchMessage(x, y, event, self.touchScreenID);
        }
                    landing:phase == TSBTouchPhaseBegan
                       live:NO
                 completion:completion];
        return;
    }
    TSBMessageForMouseNSEvent mouse = _builders.mouse;
    // Indigo has no move: touching down again at the new point moves the finger.
    BOOL down = phase != TSBTouchPhaseEnded;
    [self enqueueLegacy:^void * {
        return TSBBuildTouchMessage(mouse, x, y, down);
    }
             completion:completion];
}

- (BOOL)supportsMultiTouch {
    return _usesDTUHID;
}

- (void)sendDigitizerFrameWithFirst:(CGPoint)first second:(CGPoint)second hasSecond:(BOOL)hasSecond event:(TSBDigitizerEvent)event startEdge:(TSBDigitizerEdge)startEdge live:(BOOL)live completion:(void (^)(NSError *))completion {
    if (!_usesDTUHID) {
        completion(TSBMakeError(TSBErrorAPIMismatch, @"Multi-touch needs the dtuhidd input service (Xcode 27 or later).", nil));
        return;
    }
    [self enqueueDTUHID:^xpc_object_t {
        TSBDTUHIDContactEvent wire = event == TSBDigitizerEventStart ? TSBDTUHIDContactStart
                                   : event == TSBDigitizerEventEnd ? TSBDTUHIDContactEnd : TSBDTUHIDContactPosition;
        if (event == TSBDigitizerEventStart) self->_contactEdge = startEdge;
        TSBDigitizerEdge edge = self->_contactEdge;
        // Keep the single-touch state in step, so a later sendTouch starts a fresh contact.
        self->_hold.contactDown = event != TSBDigitizerEventEnd;
        if (!self->_hold.contactDown) self->_contactEdge = TSBDigitizerEdgeNone;
        return TSBDTUHIDTwoPointMessage(first, second, hasSecond, wire, edge, self.touchScreenID);
    }
                landing:event == TSBDigitizerEventStart
                   live:live
             completion:completion];
}

- (void)sendKeyUsage:(uint32_t)usage down:(BOOL)down completion:(void (^)(NSError *))completion {
    if (_usesDTUHID) {
        [self enqueueDTUHID:^xpc_object_t {
            [self->_hold noteKey:TSBHeldKey(0x07, usage) down:down];
            return TSBDTUHIDKeyMessage(usage, down, NO);
        }
                 completion:completion];
        return;
    }
    TSBMessageForKeyboardArbitrary keyboard = _builders.keyboard;
    [self enqueueLegacy:^void * {
        return keyboard((int32_t)usage, down ? 1 : 2);
    }
             completion:completion];
}

- (void)sendButton:(TSBButton)button down:(BOOL)down completion:(void (^)(NSError *))completion {
    if (_usesDTUHID) {
        // HID usages, as dtuhidd's hardware-button handling expects. On watchOS, Carousel reads
        // consumer Menu as the Digital Crown press, consumer 0x95 as the side button and vendor
        // 0xFF01/0x200 as the Action button ("sting").
        uint64_t page = 0x0C;
        uint64_t usage = 0;
        switch (button) {
            case TSBButtonHome: usage = 0x40; break;        // Menu (the Digital Crown on a watch)
            case TSBButtonLock: usage = 0x30; break;        // Power
            case TSBButtonSiri: usage = 0xCF; break;        // Voice Command
            case TSBButtonVolumeUp: usage = 0xE9; break;    // Volume Increment
            case TSBButtonVolumeDown: usage = 0xEA; break;  // Volume Decrement
            case TSBButtonSide: usage = 0x95; break;        // Help, Carousel's side button
            case TSBButtonAction: page = 0xFF01; usage = 0x200; break;
            case TSBButtonKeyboard: usage = 0xB8; break;    // Eject, which iOS reads as the toggle
        }
        [self enqueueDTUHID:^xpc_object_t {
            [self->_hold noteKey:TSBHeldKey(page, usage) down:down];
            return TSBDTUHIDButtonMessage(page, usage, down);
        }
                 completion:completion];
        return;
    }
    if (button == TSBButtonSide || button == TSBButtonAction) {
        // Neither the legacy side source (0xbb8) nor a HID-arbitrary 0x0C/0x95 reached Carousel on
        // watchOS 10.2; these buttons need dtuhidd.
        completion(TSBMakeError(TSBErrorAPIMismatch, @"The watch side and Action buttons need the dtuhidd input service (Xcode 27 or later).", nil));
        return;
    }
    TSBMessageForButton buttonBuilder = _builders.button;
    TSBMessageForHIDArbitrary hidArbitrary = _builders.hidArbitrary;
    int32_t direction = down ? 1 : 2;
    [self enqueueLegacy:^void * {
        switch (button) {
            // Legacy button sources, sent to the hardware-button service.
            case TSBButtonHome: return buttonBuilder(0x0, direction, TSBIndigoTargetHardware);
            case TSBButtonLock: return buttonBuilder(0x1, direction, TSBIndigoTargetHardware);
            case TSBButtonSiri: return buttonBuilder(0x400002, direction, TSBIndigoTargetHardware);
            // Volume has no legacy source: send HID consumer-page usages to the digitizer service.
            case TSBButtonVolumeUp: return hidArbitrary(TSBIndigoTargetDigitizer, 0x0C, 0xE9, direction);
            case TSBButtonVolumeDown: return hidArbitrary(TSBIndigoTargetDigitizer, 0x0C, 0xEA, direction);
            case TSBButtonKeyboard: return hidArbitrary(TSBIndigoTargetDigitizer, 0x0C, 0xB8, direction);
            case TSBButtonSide:
            case TSBButtonAction: return NULL;  // refused above
        }
        return NULL;
    }
             completion:completion];
}

- (BOOL)supportsHinge {
    return _usesDTUHID;
}

- (void)sendHingeAngle:(double)degrees completion:(void (^)(NSError *))completion {
    if (!_usesDTUHID) {
        completion(TSBMakeError(TSBErrorOperationFailed, @"This Xcode's simulator input has no hinge control.", nil));
        return;
    }
    double clamped = MIN(MAX(degrees, 0), 180);
    // Sent like every other input, without asking for a reply: the HID service never answers a
    // vendor-defined report, and a request for one comes back as an interrupted connection.
    __block BOOL encoded = YES;
    [self enqueueDTUHID:^xpc_object_t {
        // The guest's hinge sensor belongs to this connection's services: keep them.
        [self->_hold pin];
        xpc_object_t message = TSBDTUHIDHingeMessage(clamped);
        encoded = message != nil;
        return message;
    }
             completion:^(NSError *error) {
        completion(error ?: (encoded ? nil : TSBMakeError(TSBErrorOperationFailed, @"Could not encode the hinge report.", nil)));
    }];
}

- (void)sendOrientationPicker:(NSString *)value completion:(void (^)(NSError *))completion {
    if (!_usesDTUHID) {
        completion(TSBMakeError(TSBErrorOperationFailed, @"This Xcode's simulator input has no orientation sensor control.", nil));
        return;
    }
    NSString *copied = [value copy];
    __block BOOL encoded = YES;
    [self enqueueDTUHID:^xpc_object_t {
        // Like the hinge, the orientation sensor value lives in this connection's services.
        [self->_hold pin];
        xpc_object_t message = TSBDTUHIDOrientationPickerMessage(copied);
        encoded = message != nil;
        return message;
    }
             completion:^(NSError *error) {
        completion(error ?: (encoded ? nil : TSBMakeError(TSBErrorOperationFailed, @"Could not encode the orientation picker report.", nil)));
    }];
}

- (void)sendCrownRotation:(double)delta completion:(void (^)(NSError *))completion {
    if (_usesDTUHID) {
        [self enqueueDTUHID:^xpc_object_t {
            return TSBDTUHIDCrownMessage(delta);
        }
                 completion:completion];
        return;
    }
    // The legacy builder also turns the crown on watchOS 10.2 (Xcode 27), with the same units.
    typedef void *(*TSBMessageForDigitalCrown)(double delta);
    void *handle = TSBSimulatorKitHandle();
    TSBMessageForDigitalCrown crown = handle ? (TSBMessageForDigitalCrown)dlsym(handle, "IndigoHIDMessageForDigitalCrownEvent") : NULL;
    if (!crown) {
        completion(TSBMakeError(TSBErrorAPIMismatch, @"SimulatorKit no longer exports IndigoHIDMessageForDigitalCrownEvent.", nil));
        return;
    }
    [self enqueueLegacy:^void * {
        return crown(delta);
    }
             completion:completion];
}

@end
