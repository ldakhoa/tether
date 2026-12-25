// Declarations of the private Apple interfaces the bridge calls. They are protocols applied to
// `id`, never class references, so nothing private is linked. Signatures were read from the
// Objective-C runtime of Xcode 27.2 with Tools/objc-probe.

#import "TetherSimulatorBridge.h"

#import <xpc/xpc.h>

NS_ASSUME_NONNULL_BEGIN

// MARK: CoreSimulator

@protocol TSBSimServiceContextClass <NSObject>
+ (nullable id)sharedServiceContextForDeveloperDir:(NSString *)developerDir error:(NSError **)error;
@end

@protocol TSBSimServiceContext <NSObject>
- (nullable id)defaultDeviceSetWithError:(NSError **)error;
- (nullable id)deviceSetWithPath:(NSString *)path error:(NSError **)error;
@end

@protocol TSBSimDeviceSet <NSObject>
- (NSArray *)devices;
- (unsigned long long)registerNotificationHandlerOnQueue:(dispatch_queue_t)queue handler:(void (^)(NSDictionary *notification))handler;
- (BOOL)unregisterNotificationHandler:(unsigned long long)registration error:(NSError **)error;
@end

@protocol TSBSimDeviceType <NSObject>
- (NSString *)name;
- (NSString *)identifier;
- (NSString *)productFamily;
- (NSString *)modelIdentifier;
- (float)mainScreenScale;
- (BOOL)supportsFeature:(NSString *)feature;
/// The device type's `capabilities.plist`.
- (nullable NSDictionary *)capabilities;
@end

@protocol TSBSimRuntime <NSObject>
- (NSString *)identifier;
- (NSString *)versionString;
- (NSString *)platformIdentifier;
- (NSString *)buildVersionString;
/// The architectures the runtime's processes run as, such as "arm64".
- (nullable NSArray *)supportedArchStrings;
/// The runtime's root folder, as a path or a file URL.
- (id)root;
@end

@protocol TSBSimDevice <NSObject>
- (NSUUID *)UDID;
- (NSString *)name;
- (unsigned long long)state;
- (BOOL)available;
- (id)deviceType;
- (id)runtime;
- (nullable id)io;
- (void)bootAsyncWithOptions:(NSDictionary *)options completionQueue:(dispatch_queue_t)queue completionHandler:(void (^)(NSError *_Nullable error))handler;
- (void)shutdownAsyncWithCompletionQueue:(dispatch_queue_t)queue completionHandler:(void (^)(NSError *_Nullable error))handler;
- (unsigned long long)registerNotificationHandlerOnQueue:(dispatch_queue_t)queue handler:(void (^)(NSDictionary *notification))handler;
- (BOOL)unregisterNotificationHandler:(unsigned long long)registration error:(NSError **)error;
- (nullable NSDictionary *)installedAppsWithError:(NSError **)error;
- (void)setCADebugOption:(unsigned int)option enabled:(BOOL)enabled;
- (BOOL)simulateMemoryWarningWithError:(NSError **)error;
- (void)simulateMemoryWarning;
/// NSString or NSURL, depending on the CoreSimulator version.
- (nullable id)dataPath;
- (nullable id)logPath;
- (void)sendAccessibilityRequestAsync:(id)request completionQueue:(dispatch_queue_t)queue completionHandler:(void (^)(id _Nullable response))handler;
/// A send right to a Mach service in the simulator's bootstrap namespace.
- (mach_port_t)lookup:(NSString *)serviceName error:(NSError **)error;
@end

@protocol TSBSimDeviceIO <NSObject>
- (NSArray *)ioPorts;
@end

@protocol TSBSimDeviceIOPort <NSObject>
- (id)descriptor;
@end

@protocol TSBSimDisplayDescriptor <NSObject>
- (id)state;
@end

@protocol TSBSimDisplayDescriptorState <NSObject>
- (unsigned short)displayClass;
@end

@protocol TSBSimDisplayIOSurfaceRenderable <NSObject>
- (nullable id)framebufferSurface;
- (void)registerCallbackWithUUID:(NSUUID *)uuid ioSurfacesChangeCallback:(void (^)(id _Nullable surface))callback;
- (void)unregisterIOSurfacesChangeCallbackWithUUID:(NSUUID *)uuid;
@end

@protocol TSBSimDisplayRenderable <NSObject>
- (void)registerCallbackWithUUID:(NSUUID *)uuid damageRectanglesCallback:(void (^)(NSArray *rects))callback;
- (void)unregisterDamageRectanglesCallbackWithUUID:(NSUUID *)uuid;
@end

/// What CoreSimulator knows about one screen, e.g. deviceName "primary", screenID 1.
@protocol TSBSimScreenProperties <NSObject>
- (nullable NSString *)deviceName;
- (unsigned int)screenID;
@optional
- (CGSize)pixelSize;
@end

@protocol TSBSimScreen <NSObject>
- (void)registerScreenCallbacksWithUUID:(NSUUID *)uuid
                          callbackQueue:(dispatch_queue_t)queue
                          frameCallback:(void (^)(void))frameCallback
                surfacesChangedCallback:(void (^)(id _Nullable framebuffer, id _Nullable masked))surfacesCallback
              propertiesChangedCallback:(void (^)(id _Nullable properties))propertiesCallback;
- (void)unregisterScreenCallbacksWithUUID:(NSUUID *)uuid;
- (nullable id)screenProperties;
@end

// MARK: SimulatorKit

@protocol TSBLegacyHIDClient <NSObject>
- (nullable id)initWithDevice:(id)device error:(NSError **)error;
- (void)sendWithMessage:(void *)message freeWhenDone:(BOOL)freeWhenDone completionQueue:(dispatch_queue_t)queue completion:(void (^)(NSError *_Nullable error))completion;
@end

// MARK: AccessibilityPlatformTranslation

@protocol TSBAXPTranslatorClass <NSObject>
+ (nullable id)sharedInstance;
@end

@protocol TSBAXPTranslator <NSObject>
- (void)setBridgeTokenDelegate:(id)delegate;
- (void)setSupportsDelegateTokens:(BOOL)supports;
- (nullable id)frontmostApplicationWithDisplayId:(unsigned int)displayId bridgeDelegateToken:(NSString *)token;
- (nullable id)macPlatformElementFromTranslation:(id)translation;
- (nullable id)objectAtPoint:(CGPoint)point displayId:(unsigned int)displayId bridgeDelegateToken:(NSString *)token;
- (nullable id)translationApplicationObjectForPid:(int)pid;
@end

@protocol TSBAXPTranslationObject <NSObject>
- (void)setBridgeDelegateToken:(nullable NSString *)token;
- (int)pid;
@end

@protocol TSBAXPMacPlatformElement <NSObject>
- (nullable id)translation;
@end

@protocol TSBAXPTranslatorResponseClass <NSObject>
+ (id)emptyResponse;
@end

@protocol TSBAXPTranslatorResponse <NSObject>
- (nullable id)resultData;
@end

@protocol TSBAXPTranslatorRequest <NSObject>
- (NSUInteger)requestType;
- (NSUInteger)attributeType;
- (nullable NSDictionary *)parameters;
- (nullable id)translation;
@end

@protocol TSBAXPDecodable <NSObject>
- (nullable NSArray<Class> *)allowedDecodableClasses;
@end

// MARK: Helpers

/// CoreSimulator's audio port (SimAudioHostRoutable): which Mac audio device the guest plays
/// through and records from.
@protocol TSBSimAudioHostRoutable <NSObject>
- (nullable NSString *)guestOutputHostDeviceUID;
- (nullable NSString *)guestInputHostDeviceUID;
- (void)routeGuestDeviceScope:(unsigned long long)scope toHostDeviceUID:(NSString *)uid completionQueue:(dispatch_queue_t)queue completionHandler:(void (^)(NSError *_Nullable error))handler;
@end

FOUNDATION_EXPORT NSError *TSBMakeError(TSBErrorCode code, NSString *description, NSError *_Nullable underlying);
FOUNDATION_EXPORT NSError *TSBErrorFromException(NSException *exception, NSString *context);
/// Sets `*error` and returns NO unless `cls` exists and its instances respond to every selector.
FOUNDATION_EXPORT BOOL TSBRequireInstanceMethods(NSString *className, NSArray<NSString *> *selectors, NSError **error);
FOUNDATION_EXPORT BOOL TSBRequireObjectResponds(id object, NSArray<NSString *> *selectors, NSString *context, NSError **error);

/// What one read asks of the reader. All of it runs on the accessibility queue.
@interface TSBAXReader ()
/// Starts a read with nothing known. NO when the reader ended or still owes an earlier answer.
- (BOOL)beginRead;
- (void)endRead;
/// Fetches the frontmost application and its elements with everything a node needs.
- (BOOL)fetchTreeOfDisplay:(unsigned int)displayID maxElements:(NSUInteger)maxElements maxDepth:(NSUInteger)maxDepth deadline:(dispatch_time_t)deadline;
/// Hit-tests several points and fetches the elements found.
- (BOOL)fetchHitsAt:(NSArray<NSValue *> *)points display:(unsigned int)displayID deadline:(dispatch_time_t)deadline;
/// For each of these points, whose hit tests were fetched before, the frames of the bar its element
/// is part of, the bar's own first: the outermost element of the same process that still ends
/// above `height`. Empty for an element in no such bar; nil when the reader failed.
- (nullable NSArray<NSArray<NSValue *> *> *)barsAt:(NSArray<NSValue *> *)points height:(CGFloat)height deadline:(dispatch_time_t)deadline;
/// The frames of everything without children that the processes behind these points, whose hit tests
/// were fetched before, show in `area`, in document order. `known` says for each point whether
/// its element is part of what was walked through. Nil when that takes longer than `seconds`,
/// or when the reader failed.
- (nullable NSArray<NSValue *> *)pageLeavesAt:(NSArray<NSValue *> *)points area:(CGRect)area seconds:(NSTimeInterval)seconds known:(NSArray<NSNumber *> *_Nonnull *_Nonnull)known deadline:(dispatch_time_t)deadline;
/// The answer to one AXPTranslatorRequest: an AXPTranslatorResponse, NSNull when the translator in
/// the simulator had none, or nil when the reader failed.
- (nullable id)answerRequest:(id)request display:(unsigned int)displayID deadline:(dispatch_time_t)deadline;
@end

/// The SimDevice behind a TSBDevice.
@interface TSBDevice ()
@property (nonatomic, readonly) id simDevice;
- (instancetype)initWithSimDevice:(id)simDevice;
@end

@interface TSBDeviceInfo ()
- (instancetype)initWithSimDevice:(id)simDevice;
@end

/// An unresumed XPC connection to a Mach service inside the simulator (TSBHID.m).
FOUNDATION_EXPORT xpc_connection_t _Nullable TSBConnectToGuestService(id simDevice, NSString *service, NSError **error);

/// Path of the loaded SimulatorKit image, for dlsym.
FOUNDATION_EXPORT void *_Nullable TSBSimulatorKitHandle(void);

NS_ASSUME_NONNULL_END
