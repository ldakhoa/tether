// The only interface to Apple's private simulator frameworks. Everything here checks that the
// classes, selectors and functions it needs exist before calling them, catches Objective-C
// exceptions, and reports problems as NSError in TSBErrorDomain instead of crashing.

#import <CoreGraphics/CoreGraphics.h>
#import <Foundation/Foundation.h>
#import <IOSurface/IOSurfaceObjC.h>

NS_ASSUME_NONNULL_BEGIN

FOUNDATION_EXPORT NSErrorDomain const TSBErrorDomain;

/// The description of the error a tree read reports when the simulator names no application in
/// front and nothing answers hit tests either. `tether-core` (`tools/reach.rs`) matches it too.
FOUNDATION_EXPORT NSString *const TSBNoFrontmostApplication;

typedef NS_ERROR_ENUM(TSBErrorDomain, TSBErrorCode) {
    /// A private framework could not be found or loaded.
    TSBErrorFrameworkUnavailable = 1,
    /// A class, selector or function Tether relies on is missing or has an unexpected signature.
    TSBErrorAPIMismatch = 2,
    /// The simulator reported a failure. The cause is under NSUnderlyingErrorKey when known.
    TSBErrorOperationFailed = 3,
    TSBErrorTimedOut = 4,
    /// An Objective-C exception was raised inside a private framework and caught.
    TSBErrorException = 5,
    /// The object was invalidated and cannot be used any more.
    TSBErrorInvalidated = 6,
};

/// The same Xcode-local executable is used by discovery and loading.
FOUNDATION_EXPORT NSString *_Nullable TSBSimulatorKitPath(NSString *developerDirectory);

/// Loads CoreSimulator, SimulatorKit and AccessibilityPlatformTranslation with dlopen. Safe to
/// call repeatedly and from any thread; only the first call does work.
FOUNDATION_EXPORT BOOL TSBLoadFrameworks(NSString *developerDirectory, NSError **error);

/// Immutable snapshot of one simulator.
NS_SWIFT_SENDABLE
@interface TSBDeviceInfo : NSObject
@property (nonatomic, readonly, copy) NSString *udid;
@property (nonatomic, readonly, copy) NSString *name;
/// SimDeviceState: 0 creating, 1 shutdown, 2 booting, 3 booted, 4 shutting down.
@property (nonatomic, readonly) NSUInteger state;
@property (nonatomic, readonly) BOOL available;
@property (nonatomic, readonly, copy, nullable) NSString *runtimeIdentifier;
@property (nonatomic, readonly, copy, nullable) NSString *runtimeVersion;
@property (nonatomic, readonly, copy, nullable) NSString *runtimePlatformIdentifier;
/// The runtime's build, such as "23D8133", when known.
@property (nonatomic, readonly, copy, nullable) NSString *runtimeBuild;
/// The runtime's root folder on the Mac (the one holding its System folder), when known.
@property (nonatomic, readonly, copy, nullable) NSString *runtimeRoot;
/// The architectures the runtime supports, such as "arm64"; empty when unknown.
@property (nonatomic, readonly, copy) NSArray<NSString *> *runtimeArchitectures;
@property (nonatomic, readonly, copy, nullable) NSString *deviceTypeIdentifier;
@property (nonatomic, readonly, copy, nullable) NSString *deviceTypeName;
@property (nonatomic, readonly, copy, nullable) NSString *productFamily;
@property (nonatomic, readonly, copy, nullable) NSString *modelIdentifier;
@property (nonatomic, readonly) BOOL supportsFaceID;
@property (nonatomic, readonly) BOOL supportsTouchID;
/// Points-to-pixels scale of the main screen, or 0 when unknown.
@property (nonatomic, readonly) double mainScreenScale;
/// How many built-in screens the device type has: two on a foldable, 0 when unknown.
@property (nonatomic, readonly) NSUInteger integratedScreenCount;
/// The device's data folder on the Mac (…/CoreSimulator/Devices/<UDID>/data), when known.
@property (nonatomic, readonly, copy, nullable) NSString *dataPath;
/// Where the device's system log goes on the Mac (…/Logs/CoreSimulator/<UDID>), when known.
@property (nonatomic, readonly, copy, nullable) NSString *logPath;
- (instancetype)init NS_UNAVAILABLE;
@end

@class TSBDevice;

/// A simulator device set of one developer directory.
NS_SWIFT_SENDABLE
@interface TSBDeviceSet : NSObject
+ (nullable instancetype)defaultSetWithDeveloperDirectory:(NSString *)developerDirectory error:(NSError **)error NS_SWIFT_NAME(defaultSet(developerDirectory:));
+ (nullable instancetype)deviceSetAtPath:(NSString *)path developerDirectory:(NSString *)developerDirectory error:(NSError **)error NS_SWIFT_NAME(deviceSet(atPath:developerDirectory:));
- (instancetype)init NS_UNAVAILABLE;

- (NSArray<TSBDeviceInfo *> *)deviceInfos;
- (nullable TSBDevice *)deviceWithUDID:(NSString *)udid;

/// Calls `handler` on a private serial queue whenever a device is added, removed or changes
/// state. One observer at a time; a second call replaces the first.
- (BOOL)startObservingWithHandler:(void (NS_SWIFT_SENDABLE ^)(void))handler error:(NSError **)error;
- (void)stopObserving;
@end

/// One simulator.
NS_SWIFT_SENDABLE
@interface TSBDevice : NSObject
@property (nonatomic, readonly, copy) NSString *udid;
- (instancetype)init NS_UNAVAILABLE;
- (TSBDeviceInfo *)info;

/// Boots headless and outliving this process. `completion` runs when CoreSimulator reports the
/// device booted, which is earlier than "ready to use".
- (void)bootWithCompletion:(void (NS_SWIFT_SENDABLE ^)(NSError *_Nullable error))completion;
/// The same, with variables for the device's `launchd_sim`, which hands them on to every program
/// it starts.
- (void)bootWithEnvironment:(NSDictionary<NSString *, NSString *> *)environment
                 completion:(void (NS_SWIFT_SENDABLE ^)(NSError *_Nullable error))completion NS_SWIFT_NAME(boot(environment:completion:));
- (void)shutdownWithCompletion:(void (NS_SWIFT_SENDABLE ^)(NSError *_Nullable error))completion;

/// Bundle identifier to the installed app's info dictionary. Blocks while CoreSimulator answers.
- (nullable NSDictionary<NSString *, NSDictionary<NSString *, id> *> *)installedAppsWithError:(NSError **)error;
- (BOOL)setCADebugOption:(NSString *)option enabled:(BOOL)enabled error:(NSError **)error NS_SWIFT_NAME(setCADebugOption(_:enabled:));
- (BOOL)simulateMemoryWarningWithError:(NSError **)error NS_SWIFT_NAME(simulateMemoryWarning());
@end

/// A built-in screen of a booted simulator (not CarPlay or external displays).
///
/// Most devices have one. A foldable (iPhone Duo) has two: screen 1, "primary", is the cover
/// display (466x678 pt) and screen 3, "primary-1", the inner display (669x951 pt). Both stay
/// powered; the guest draws on the one that goes with the posture and blanks the other, so `lit`
/// is what says which one is in use.
/// How likely a built-in screen is the one in use; the lowest rank wins. Lit screens come first,
/// lowest ID first; with none lit (mid-fold), the one CoreSimulator calls "primary".
FOUNDATION_EXPORT NSInteger TSBScreenRank(NSInteger screenID, BOOL isPrimary, BOOL isLit);
/// NO when every sampled pixel of the surface is black, which is how a screen the guest turned off
/// looks. A surface in a format this cannot read counts as showing content.
FOUNDATION_EXPORT BOOL TSBSurfaceShowsContent(IOSurface *surface);

NS_SWIFT_SENDABLE
@interface TSBDisplay : NSObject
/// The built-in screen in use: the lit one, else the one CoreSimulator calls "primary".
+ (nullable instancetype)mainDisplayOfDevice:(TSBDevice *)device error:(NSError **)error;
/// Every built-in (display class 0) screen, by screen ID.
+ (nullable NSArray<TSBDisplay *> *)integratedDisplaysOfDevice:(TSBDevice *)device error:(NSError **)error;
- (instancetype)init NS_UNAVAILABLE;

/// CoreSimulator's screen ID; the guest's CADisplay uses the same number.
@property (nonatomic, readonly) NSInteger screenID;
/// "primary", "primary-1", ... or nil when CoreSimulator does not say.
@property (nonatomic, readonly, copy, nullable) NSString *deviceName;
/// The pixel size CoreSimulator reports, even while the screen has no surface.
@property (nonatomic, readonly) CGSize pixelSize;
/// YES while the guest shows something on this screen. A screen it turned off still has a
/// surface, but it is black. Always YES for a device's only screen.
@property (nonatomic, readonly, getter=isLit) BOOL lit;

/// Current framebuffer surface. The simulator renders into it in place.
@property (nonatomic, readonly, nullable) IOSurface *framebufferSurface;
/// Which callback API the display uses, for diagnostics: "screen" or "legacy".
@property (nonatomic, readonly, copy) NSString *callbackKind;

/// Registers for frame and surface-replacement callbacks. Handlers run on a private serial queue.
- (BOOL)startWithFrameHandler:(void (NS_SWIFT_SENDABLE ^)(void))frameHandler
               surfaceHandler:(void (NS_SWIFT_SENDABLE ^)(IOSurface *_Nullable surface))surfaceHandler
                        error:(NSError **)error;
/// As above, and `propertiesHandler` runs when the screen's properties change.
- (BOOL)startWithFrameHandler:(void (NS_SWIFT_SENDABLE ^)(void))frameHandler
               surfaceHandler:(void (NS_SWIFT_SENDABLE ^)(IOSurface *_Nullable surface))surfaceHandler
            propertiesHandler:(nullable void (NS_SWIFT_SENDABLE ^)(void))propertiesHandler
                        error:(NSError **)error;
/// Unregisters every callback. Safe to call more than once.
- (void)stop;
@end

typedef NS_ENUM(NSInteger, TSBButton) {
    TSBButtonHome,
    TSBButtonLock,
    TSBButtonSiri,
    TSBButtonVolumeUp,
    TSBButtonVolumeDown,
    /// Apple Watch side button: Control Center on a press, the power-off sheet when held.
    TSBButtonSide,
    /// Apple Watch Ultra Action button.
    TSBButtonAction,
    /// The key that shows and hides the on-screen keyboard while a hardware one is attached.
    TSBButtonKeyboard,
};

typedef NS_ENUM(NSInteger, TSBTouchPhase) {
    TSBTouchPhaseBegan,
    TSBTouchPhaseMoved,
    TSBTouchPhaseEnded,
};

typedef NS_ENUM(NSInteger, TSBDigitizerEvent) {
    TSBDigitizerEventStart,
    TSBDigitizerEventPosition,
    TSBDigitizerEventEnd,
};

/// The edge of the native framebuffer where a touch begins, as encoded by dtuhidd.
typedef NS_ENUM(NSUInteger, TSBDigitizerEdge) {
    TSBDigitizerEdgeNone = 0,
    TSBDigitizerEdgeTop = 1,
    TSBDigitizerEdgeLeft = 2,
    TSBDigitizerEdgeBottom = 3,
    TSBDigitizerEdgeRight = 4,
};

/// What keeps a simulator input connection open after input stops: a finger or key still down,
/// or state the guest keeps only while the connection lasts (a foldable's hinge and orientation
/// sensor). Not thread-safe: `TSBHIDClient` uses it on its send queue.
@interface TSBInputHold : NSObject
@property (nonatomic) BOOL contactDown;
@property (nonatomic, readonly) BOOL pinned;
/// A key or button, as `(usage page << 32) | usage`, going down or up.
- (void)noteKey:(uint64_t)key down:(BOOL)down;
/// Keeps the connection for the rest of the client's life.
- (void)pin;
/// The guest dropped the connection, and with it every contact and key that was down.
- (void)forgetHeldInput;
@property (nonatomic, readonly) BOOL canRelease;
@end

/// When a touch may go out after the input connection was opened. The guest announces the virtual
/// devices of a new connection one after the other, and an app may rebuild the screen it shows when
/// a pointing device comes or goes, which cancels a touch that is already down. So a finger lands
/// only once the devices have settled. Times are seconds on any one monotonic clock.
/// Not thread-safe: `TSBHIDClient` uses it on its send queue.
@interface TSBInputPacer : NSObject
/// How long the devices of a new connection take to settle; 0 for a guest that needs no wait.
- (instancetype)initWithSettleInterval:(NSTimeInterval)settleInterval;
- (void)connectionOpenedAt:(NSTimeInterval)now;
/// When to send input that arrived at `arrival`. `landing` is a contact's first frame, the only
/// input that waits. `lastDue` is when the input queued before it goes out, or 0 with none queued.
- (NSTimeInterval)dueForInputAt:(NSTimeInterval)arrival landing:(BOOL)landing after:(NSTimeInterval)lastDue;
/// The same for a frame a person is drawing now. The frames after a finger that had to wait are
/// held back as long as it was, so a flick keeps its speed and a long press its length; a longer
/// drag catches up little by little while it moves, and the next tap in the time between the two.
- (NSTimeInterval)dueForLiveFrameAt:(NSTimeInterval)arrival landing:(BOOL)landing after:(NSTimeInterval)lastDue;
@end

/// How long the devices of a new input connection take to settle on a runtime, in seconds: 0 when
/// the guest gets no pointing device from it.
FOUNDATION_EXPORT NSTimeInterval TSBInputSettleInterval(NSString *_Nullable platformIdentifier, NSString *_Nullable runtimeVersion);

/// Runs `block` on `queue` after `delay`, without the slack of `dispatch_after`, which may come a
/// tenth of the delay late. The frames of a drag are about 16 ms apart, so with that slack some go
/// out together and the app sees only the last of them.
FOUNDATION_EXPORT void TSBDispatchPrecisely(NSTimeInterval delay, dispatch_queue_t queue, dispatch_block_t block);

/// Sends touch, keyboard and button input to a booted simulator.
///
/// Uses the guest's `dtuhidd` service when CoreSimulator has it (Xcode 27 and later), because
/// those guests drop SimulatorKit's legacy Indigo input; older toolchains use the legacy client.
/// Input reaches the device in the order the send methods are called, from any thread.
///
/// The dtuhidd connection is closed once input has been idle for `idleReleaseInterval` with
/// nothing held down, and opened again by the next send: while it is open, another tool's quick
/// taps on the same simulator can be dropped by the guest. A touch that opens it lands once the
/// connection's devices have settled (see `TSBInputPacer`); `prepareForInput` opens it ahead.
NS_SWIFT_SENDABLE
@interface TSBHIDClient : NSObject
- (nullable instancetype)initWithDevice:(TSBDevice *)device error:(NSError **)error;
- (instancetype)init NS_UNAVAILABLE;

/// "dtuhid" or "indigo".
@property (nonatomic, readonly, copy) NSString *transportName;
/// Seconds without input after which the dtuhidd connection is closed; 0 keeps it open. Read when
/// input is sent. The default is 1.
@property (atomic) NSTimeInterval idleReleaseInterval;
/// Opens the connection if an idle release closed it, or keeps it for another idle interval. Call
/// it when a touch is coming but its place is still being worked out: the wait passes meanwhile.
- (void)prepareForInput;
/// YES while the dtuhidd connection is open.
@property (nonatomic, readonly) BOOL holdsInputConnection;

/// A single-finger contact at a position given as a fraction (0…1) of the main display, from
/// its top-left corner.
- (void)sendTouchAtX:(double)x y:(double)y phase:(TSBTouchPhase)phase completion:(void (NS_SWIFT_SENDABLE ^)(NSError *_Nullable error))completion;
/// The screen touches land on: 0, the default, is the device's main screen; a foldable's inner
/// screen is named by its screen ID. Only the dtuhidd transport reads it.
@property (atomic) NSUInteger touchScreenID;
/// YES when two-finger frames can be sent (the dtuhidd transport).
@property (nonatomic, readonly) BOOL supportsMultiTouch;
/// One digitizer frame with one or two contacts, positions as fractions of the main display.
/// The caller tracks the gesture: `start` when the first finger lands, `end` when the last lifts.
/// `startEdge` is read on the first frame and carried through the rest of the gesture.
/// `completion` runs once the frame is sent, except for a `live` frame, one a person is drawing
/// now: when it has to wait, `completion` runs as soon as it is queued, so that the frames after it
/// keep coming and are sent as far apart as they were drawn.
- (void)sendDigitizerFrameWithFirst:(CGPoint)first second:(CGPoint)second hasSecond:(BOOL)hasSecond event:(TSBDigitizerEvent)event startEdge:(TSBDigitizerEdge)startEdge live:(BOOL)live completion:(void (NS_SWIFT_SENDABLE ^)(NSError *_Nullable error))completion
    NS_SWIFT_NAME(sendDigitizerFrame(withFirst:second:hasSecond:event:startEdge:live:completion:));
/// A USB HID keyboard usage (page 0x07).
- (void)sendKeyUsage:(uint32_t)usage down:(BOOL)down completion:(void (NS_SWIFT_SENDABLE ^)(NSError *_Nullable error))completion;
- (void)sendButton:(TSBButton)button down:(BOOL)down completion:(void (NS_SWIFT_SENDABLE ^)(NSError *_Nullable error))completion;
/// One step of Digital Crown rotation, positive turning up (content scrolls toward its end).
/// The guest integrates steps over time, so a turn is many small steps about 8–16 ms apart:
/// one step on its own barely registers. Units are the guest's; 10 steps of 1.0 moved a SwiftUI
/// crown value at medium sensitivity by about 0.36 on watchOS 10.2.
- (void)sendCrownRotation:(double)delta completion:(void (NS_SWIFT_SENDABLE ^)(NSError *_Nullable error))completion;
/// YES when the hinge of a foldable can be set (the dtuhidd transport).
@property (nonatomic, readonly) BOOL supportsHinge;
/// Opens a foldable's hinge to `degrees` (0 closed, 180 flat), as Xcode's hinge slider does: a
/// vendor-defined HID report that the guest's HID service hands to the hinge sensor. `completion`
/// runs once the report is sent (the service never answers one); the display that goes with the
/// new angle lights shortly after.
- (void)sendHingeAngle:(double)degrees completion:(void (NS_SWIFT_SENDABLE ^)(NSError *_Nullable error))completion;
/// Sets a foldable simulator's virtual orientation sensor, as Xcode's V68 Device Hub plugin does:
/// a vendor-defined HID report (`orientation-picker-control`, `type: "enum"`) with `value` in
/// `"portrait"`, `"pud"`, `"landscape-left"`, `"landscape-right"`.
- (void)sendOrientationPicker:(NSString *)value completion:(void (NS_SWIFT_SENDABLE ^)(NSError *_Nullable error))completion;
/// Waits briefly for input already sent to be delivered, then releases the connection. Later
/// sends fail with TSBErrorInvalidated.
- (void)invalidate;
@end

/// What `-[TSBHIDClient sendHingeAngle:completion:]` sends for `degrees`, for tests: the
/// message type, feature identifier, usage page, usage and version, and the report decoded
/// again under "report".
FOUNDATION_EXPORT NSDictionary<NSString *, id> *TSBHingeMessageSummary(double degrees);

/// What `-[TSBHIDClient sendOrientationPicker:completion:]` sends for `value`, for tests.
FOUNDATION_EXPORT NSDictionary<NSString *, id> *TSBOrientationPickerMessageSummary(NSString *value);

/// The guest's device-orientation service (`dthidd`, Xcode 27 and later): the orientation the
/// simulated accelerometer reports, as UIDeviceOrientation names ("portrait", "landscapeLeft",
/// "landscapeRight", "portraitUpsideDown", "faceUp", "faceDown", "unknown").
NS_SWIFT_SENDABLE
@interface TSBOrientationClient : NSObject
- (nullable instancetype)initWithDevice:(TSBDevice *)device error:(NSError **)error;
- (instancetype)init NS_UNAVAILABLE;
/// `completion` runs on a private queue with the current orientation, or an error.
- (void)currentOrientationWithTimeout:(NSTimeInterval)timeout completion:(void (NS_SWIFT_SENDABLE ^)(NSString *_Nullable orientation, NSError *_Nullable error))completion;
/// Turns the device; `completion` gets the orientation the service reports afterwards.
- (void)setOrientation:(NSString *)orientation timeout:(NSTimeInterval)timeout completion:(void (NS_SWIFT_SENDABLE ^)(NSString *_Nullable orientation, NSError *_Nullable error))completion;
- (void)invalidate;
@end

/// One accessibility element.
NS_SWIFT_SENDABLE
/// The Mac audio devices a simulator plays through and records from (Simulator.app's I/O >
/// Audio Output and Audio Input menus). Device UIDs are Core Audio UIDs; `TSBAudioSystemDefaultUID`
/// means "follow the Mac's default device".
FOUNDATION_EXPORT NSString *const TSBAudioSystemDefaultUID;

NS_SWIFT_SENDABLE
@interface TSBAudioRoutes : NSObject
- (instancetype)init NS_UNAVAILABLE;
/// Fails with TSBErrorAPIMismatch when this CoreSimulator has no audio routing port.
+ (nullable instancetype)routesOfDevice:(TSBDevice *)device error:(NSError **)error NS_SWIFT_NAME(init(device:));
/// The UID the device's output (or input) is routed to.
- (nullable NSString *)hostDeviceUIDForInput:(BOOL)input error:(NSError **)error;
/// Routes output (or input) to a Mac device. An unknown UID makes CoreSimulator fall back to the
/// Mac's current default device, so callers check the UID first.
- (void)routeInput:(BOOL)input toHostDeviceUID:(NSString *)uid timeout:(NSTimeInterval)timeout completion:(void (NS_SWIFT_SENDABLE ^)(NSError *_Nullable error))completion;
@end

@interface TSBAXNode : NSObject
/// Unanswered hit tests while a WebContent process is starting in this simulator.
@property (nonatomic, readonly) BOOL webContentStarting;
/// Elements of the app answer no hit test where they are, while a web page is getting ready: the
/// page covers them already and has nothing to say yet.
@property (nonatomic, readonly) BOOL webContentPending;
/// What another process draws over the app was not seen whole, or not which elements it hides.
/// Another read is likely to do better.
@property (nonatomic, readonly) BOOL partial;
/// A hit from WebKit can be a plain button or text leaf with no web container.
@property (nonatomic, readonly) BOOL webContent;
@property (nonatomic, readonly, copy, nullable) NSString *role;
@property (nonatomic, readonly, copy, nullable) NSString *subrole;
@property (nonatomic, readonly, copy, nullable) NSString *label;
@property (nonatomic, readonly, copy, nullable) NSString *value;
@property (nonatomic, readonly, copy, nullable) NSString *identifier;
@property (nonatomic, readonly, copy, nullable) NSString *help;
/// A text field's placeholder, which the translator also reports as the value of an empty
/// field. Nil for other elements.
@property (nonatomic, readonly, copy, nullable) NSString *placeholder;
@property (nonatomic, readonly) CGRect frame;
/// Whether this frame fits in the strip reserved for probing status items.
@property (nonatomic, readonly) BOOL inStatusBarRegion;
@property (nonatomic, readonly) BOOL springBoardClock;
@property (nonatomic, readonly) BOOL enabled;
@property (nonatomic, readonly) BOOL selected;
@property (nonatomic, readonly) BOOL focused;
@property (nonatomic, readonly) BOOL verifiedFieldText;
/// Process of the application the element belongs to, or 0.
@property (nonatomic, readonly) int pid;
@property (nonatomic, readonly, copy) NSArray<TSBAXNode *> *children;
- (instancetype)init NS_UNAVAILABLE;
@end

/// Hit-test locations for one display. Only the version can be read off the accessibility queue.
/// The version changes with input or a new picture outside a freshly checked
/// native button. The high bit marks a version computed outside that button.
/// Zero means the frame is unknown.
/// The part of a leaf of the app's tree that hit-test sampling takes as answering for itself, so
/// no hit test there looks for elements the tree lacks. Never the top of the screen, where the
/// status bar and a navigation bar draw over content scrolled under them, nor the bottom, where a
/// tab bar or a bottom toolbar does. NSZeroRect for none.
FOUNDATION_EXPORT NSRect TSBAXLeafCover(NSRect frame, CGFloat screenHeight);

NS_SWIFT_SENDABLE
@interface TSBAXSamplingPlan : NSObject
- (instancetype)init NS_UNAVAILABLE;
- (instancetype)initWithFrameVersion:(uint64_t (NS_SWIFT_SENDABLE ^)(NSArray<NSValue *> *buttons))frameVersion
                   stripVersion:(uint64_t (NS_SWIFT_SENDABLE ^)(void))stripVersion;
/// A thread-safe sample for deciding when to start the next accessibility walk.
@property (nonatomic, readonly) uint64_t currentVersion;
@end

/// The connection to a program inside the simulator that answers accessibility requests many at a
/// time. A read that gets one uses it for every request; when it fails, the read starts over
/// through CoreSimulator, so a reader only ever makes a read faster.
NS_SWIFT_SENDABLE
@interface TSBAXReader : NSObject
- (instancetype)init NS_UNAVAILABLE;
/// Takes over both descriptors: the program's standard input and its standard output.
- (instancetype)initWithInput:(int)input output:(int)output;
/// Blocks until the program says it can answer. Call once, before the first read.
- (BOOL)waitUntilReady:(NSTimeInterval)timeout NS_SWIFT_NAME(waitUntilReady(_:));
@end

/// What a hit test at an element of the frontmost app answered.
typedef NS_ENUM(NSInteger, TSBAXHitAnswer) {
    /// Nothing answered.
    TSBAXHitAnswerNothing,
    /// The app itself, or something that does not cover the element.
    TSBAXHitAnswerApp,
    /// Another process that draws over the app there.
    TSBAXHitAnswerOther,
};

/// Reads the iOS accessibility tree through AccessibilityPlatformTranslation and CoreSimulator.
NS_SWIFT_SENDABLE
@interface TSBAccessibility : NSObject
- (instancetype)init NS_UNAVAILABLE;

/// Reads the frontmost application's tree on `displayID` (0 for the default display). Reads run
/// one at a time on a private queue. Every request to the simulator is bounded by what is left of
/// `timeout`, after which the read finishes with whatever it has and `truncated` set.
/// `maxElements` bounds the size. `completion` runs on an arbitrary queue.
///
/// With a non-zero `sampleSize` (the display in its own space, in points), parts of the
/// screen that no element of the tree covers are hit-tested on a grid, and elements found that
/// way and missing from the tree come back in `extras` without children: web content, remote
/// views and other processes' elements the tree walk cannot reach.
/// A recheck before input or after a full observation can use the plan if the
/// layout and the previously sampled parts of the picture are unchanged.
///
/// The simulator hit-tests in the display's own space, while the sampling works upright for the
/// interface. When the frontmost interface is turned (its size differs from `sampleSize`),
/// `nativePoint` turns a point upright for an interface of the given size into the display's
/// space; nil leaves points as they are.
+ (void)readTreeOfDevice:(TSBDevice *)device
                  reader:(nullable TSBAXReader *)reader
               displayID:(unsigned int)displayID
                 timeout:(NSTimeInterval)timeout
             maxElements:(NSUInteger)maxElements
                maxDepth:(NSUInteger)maxDepth
              sampleSize:(CGSize)sampleSize
             nativePoint:(nullable CGPoint (NS_SWIFT_SENDABLE ^)(CGPoint point, CGSize interfaceSize))nativePoint
            samplingPlan:(nullable TSBAXSamplingPlan *)samplingPlan
                 recheck:(BOOL)recheck
         observedVersion:(uint64_t)observedVersion
              completion:(void (NS_SWIFT_SENDABLE ^)(TSBAXNode *_Nullable root, NSArray<TSBAXNode *> *extras, BOOL truncated, NSError *_Nullable error))completion;

/// The element drawn at `point`, which is upright for the app's interface like the frames of the
/// tree. `nativePoint` turns such a point into the display's own space, where the simulator
/// hit-tests.
+ (void)hitTestDevice:(TSBDevice *)device
               reader:(nullable TSBAXReader *)reader
            displayID:(unsigned int)displayID
       interfacePoint:(CGPoint)point
          nativePoint:(CGPoint (NS_SWIFT_SENDABLE ^)(CGPoint))nativePoint
              timeout:(NSTimeInterval)timeout
           completion:(void (NS_SWIFT_SENDABLE ^)(TSBAXNode *_Nullable hit, NSError *_Nullable error))completion
    NS_SWIFT_NAME(hitTest(_:reader:displayID:interfacePoint:nativePoint:timeout:completion:));

/// SpringBoard owns the window controls. An app's tree does not include the other visible app.
/// Return SpringBoard's tree and the process at each sample point (0 for no hit).
+ (void)readSplitViewOfDevice:(TSBDevice *)device
                    displayID:(unsigned int)displayID
               springBoardPID:(int)springBoardPID
                       points:(NSArray<NSValue *> *)points
                      timeout:(NSTimeInterval)timeout
                   completion:(void (NS_SWIFT_SENDABLE ^)(TSBAXNode *_Nullable root, NSArray<NSNumber *> *pids, NSError *_Nullable error))completion;

/// Whether an element of the screen (`role`, `frame`) is hidden behind what another process draws
/// over the app, from what a hit test at its centre answered. `inApp` says the element is the
/// frontmost app's own; `coverFrame` and `coverIsWeb` describe the other process's element when
/// `answer` is `TSBAXHitAnswerOther`. `webPageOnTop` says a web page of another process was found
/// drawn over the app.
+ (BOOL)isElementHiddenWithRole:(nullable NSString *)role frame:(CGRect)frame inApp:(BOOL)inApp answer:(TSBAXHitAnswer)answer
                      coverFrame:(CGRect)coverFrame coverIsWeb:(BOOL)coverIsWeb webPageOnTop:(BOOL)webPageOnTop screenSize:(CGSize)size;

/// The frame of an element found by hit-testing at `point`, in the interface's space: on a turned
/// iPad, SpringBoard answers for the status bar with frames in the display's own portrait space,
/// while hit-test points and the app's elements are upright for the interface of `size`. Returns
/// `frame` unchanged unless it misses the point and a quarter turn of it holds the point.
+ (CGRect)uprightFrame:(CGRect)frame hitAt:(CGPoint)point interfaceSize:(CGSize)size;

/// Where an element found by hit-testing at `point` is on screen, when its reported `frame` may
/// be in another space: elements another process draws inside the app (a system sheet, a Home
/// Screen widget) report frames in their own window's space. `elementAt` says whether a hit test
/// at a screen point answers with that element. On success `offset` is what to add to the
/// reported frame's origin: zero when the element is at its frame after all. Returns NO when the
/// element cannot be placed reliably: the region that answers with it is not its frame's size.
+ (BOOL)placeFrame:(CGRect)frame hitAt:(CGPoint)point elementAt:(BOOL (NS_NOESCAPE ^)(CGPoint))elementAt offset:(CGPoint *)offset;

/// Process identifier of the frontmost application, without reading its tree. If the simulator
/// names no application and `sampleSize` is non-zero, returns the PIDs of processes whose
/// elements can be found by hit-testing the display. The caller can map those PIDs to app jobs.
+ (void)frontmostApplicationPIDOfDevice:(TSBDevice *)device
                              displayID:(unsigned int)displayID
                                timeout:(NSTimeInterval)timeout
                             sampleSize:(CGSize)sampleSize
                             completion:(void (NS_SWIFT_SENDABLE ^)(int pid, NSArray<NSNumber *> *sampledPIDs, NSError *_Nullable error))completion;
@end

/// Times one stage of a read for `TETHER_TRACE_FILE`. `TSBTraceBegin` returns 0 when nothing is traced,
/// and `TSBTraceEnd` then does nothing.
FOUNDATION_EXPORT uint64_t TSBTraceBegin(void);
FOUNDATION_EXPORT void TSBTraceEnd(const char *stage, uint64_t begun);

/// Unpacks the one application in an IPA into a new, empty directory owned by the caller.
/// The caller removes the directory on success and failure.
FOUNDATION_EXPORT NSURL *_Nullable TSBStageSimulatorApp(NSURL *archive, NSURL *directory, NSError **error);

/// The profile as this Mac's kernel takes it. macOS has the compiler, but documents neither it nor
/// the language of profiles; the error says what is wrong with the profile, or that this macOS
/// has no such compiler.
FOUNDATION_EXPORT NSData *_Nullable TSBCompileSandboxProfile(NSString *profile, NSError **error);

/// Whether the kernel has the process in a sandbox: 1 yes, 0 no, -1 when it cannot be told
/// (the process is gone, or this macOS lacks the function).
FOUNDATION_EXPORT int TSBProcessIsSandboxed(pid_t pid);

NS_ASSUME_NONNULL_END
