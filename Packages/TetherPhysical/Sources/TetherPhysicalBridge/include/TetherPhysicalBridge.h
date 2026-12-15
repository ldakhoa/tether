// Live input for a real iPhone or iPad, over the HID service the device itself offers to Xcode.
//
// A device paired with this Mac and connected (on a cable or over Wi-Fi) is reachable through
// the CoreDevice tunnel: an IPv6 network between the Mac and the device. Its
// RemoteServiceDiscovery port lists the services it offers. One of them,
// com.apple.coredevice.hid.indigo, belongs to dtuhidd in the Developer Disk Image, the daemon that
// posts digitizer and button events for Xcode's Device Hub. It speaks RemoteXPC, so this bridge
// opens a TCP connection to it through the tunnel and hands that socket to RemoteXPC.framework
// (loaded with dlopen; every function is looked up before use) to exchange XPC dictionaries.
//
// Errors are NSError in TPBErrorDomain; nothing here raises or crashes when the private framework
// is missing or has changed.

#import <CoreGraphics/CoreGraphics.h>
#import <Foundation/Foundation.h>
#import <xpc/xpc.h>

NS_ASSUME_NONNULL_BEGIN

FOUNDATION_EXPORT NSErrorDomain const TPBErrorDomain;

typedef NS_ERROR_ENUM(TPBErrorDomain, TPBErrorCode) {
    /// RemoteXPC.framework could not be loaded, or lacks a function the bridge needs.
    TPBErrorFrameworkUnavailable = 1,
    /// The TCP connection through the tunnel could not be made. The cause is under
    /// NSUnderlyingErrorKey (a POSIX error).
    TPBErrorConnectFailed = 2,
    /// The device closed the connection or never finished the RemoteXPC handshake.
    TPBErrorConnectionClosed = 3,
    TPBErrorTimedOut = 4,
    /// The device answered with something other than its list of services.
    TPBErrorUnexpectedReply = 5,
    /// The connection was closed here and cannot be used any more.
    TPBErrorInvalidated = 6,
};

/// The name of the device's HID service in its RemoteServiceDiscovery listing.
FOUNDATION_EXPORT NSString *const TPBIndigoHIDServiceName;
FOUNDATION_EXPORT NSString *const TPBAccessibilityServiceName;

/// One service in a device's RemoteServiceDiscovery listing.
NS_SWIFT_SENDABLE
@interface TPBRemoteService : NSObject
@property (nonatomic, readonly, copy) NSString *name;
/// The TCP port on the device's tunnel address, or 0 when the listing gives none.
@property (nonatomic, readonly) uint16_t port;
/// CoreDevice feature identifiers the service offers.
@property (nonatomic, readonly, copy) NSArray<NSString *> *features;
/// The hardware identifier from the handshake, for checking a tunnel before reading a screen.
@property (nonatomic, readonly, copy, nullable) NSString *deviceUDID;
/// Whether this port can be used directly through the tunnel, without a socket encryption layer.
@property (nonatomic, readonly) BOOL acceptsDirectConnection;
- (instancetype)init NS_UNAVAILABLE;
@end

/// The services in a RemoteServiceDiscovery handshake message, by name, or nil when the message
/// is not a handshake. Exposed for tests.
FOUNDATION_EXPORT NSDictionary<NSString *, TPBRemoteService *> *_Nullable TPBServicesFromHandshake(xpc_object_t message);

/// Connects to `port` on the device's tunnel address and reads the services its
/// RemoteServiceDiscovery handshake lists, then closes the connection. Sends nothing but the
/// RemoteXPC handshake. `completion` runs once, on an internal queue.
FOUNDATION_EXPORT void TPBReadServiceListing(NSString *address, uint16_t port, NSTimeInterval timeout,
                                             void (NS_SWIFT_SENDABLE ^completion)(NSDictionary<NSString *, TPBRemoteService *> *_Nullable services, NSError *_Nullable error))
    NS_SWIFT_NAME(TPBReadServiceListing(address:port:timeout:completion:));

// MARK: Accessibility

/// Read-only substitutes for the two private classes in a device's accessibility archive.
/// No bridge delegate is installed on the process-wide simulator accessibility translator.
@interface TPBAXReference : NSObject <NSSecureCoding>
@property (nonatomic, readonly) int32_t pid;
@property (nonatomic, readonly) uint64_t objectID;
@property (nonatomic, readonly) BOOL application;
@end

@interface TPBAXResponse : NSObject <NSSecureCoding>
@property (nonatomic, readonly) int64_t requestType;
@property (nonatomic, readonly) int64_t attribute;
@property (nonatomic, readonly) int64_t errorCode;
@property (nonatomic, readonly, nullable) TPBAXReference *target;
@property (nonatomic, readonly, nullable) id result;
@end

/// Decode only the expected class. A malformed archive, including one that raises an
/// Objective-C exception, returns nil.
FOUNDATION_EXPORT id _Nullable TPBAXUnarchive(NSData *data, Class expected);

typedef NS_ENUM(uint64_t, TPBDigitizerEvent) {
    /// The first finger lands.
    TPBDigitizerEventStart = 0,
    TPBDigitizerEventPosition = 1,
    /// The last finger lifts.
    TPBDigitizerEventEnd = 2,
};

/// An open connection to the device's dtuhidd. Sends are ordered and do not wait for the
/// device: RemoteXPC writes them in the order they were made. A connection the device closes
/// calls `invalidationHandler` once and refuses every send after it.
NS_SWIFT_SENDABLE
@interface TPBHIDConnection : NSObject

/// Connects to the HID service's `port` on the device's tunnel `address` and waits for the
/// RemoteXPC handshake to finish. Sends no input. `completion` runs once, on an internal queue.
+ (void)openToAddress:(NSString *)address
                 port:(uint16_t)port
              timeout:(NSTimeInterval)timeout
           completion:(void (NS_SWIFT_SENDABLE ^)(TPBHIDConnection *_Nullable connection, NSError *_Nullable error))completion
    NS_SWIFT_NAME(open(address:port:timeout:completion:));

- (instancetype)init NS_UNAVAILABLE;

/// Called once, on an internal queue, when the device closes the connection or it fails.
/// Not called for `invalidate`.
@property (atomic, copy, nullable) void (NS_SWIFT_SENDABLE ^invalidationHandler)(NSError *error);

@property (atomic, readonly, getter=isInvalidated) BOOL invalidated;

/// One digitizer frame: contact positions as 0…1 fractions of the main screen in its native
/// orientation, `pointTwo` only while a second finger is down. `edge` (dtuhidd's numbering,
/// TetherCore's DigitizerEdge) names the screen edge the contact started on.
- (BOOL)sendDigitizerFrameWithFirst:(CGPoint)first
                             second:(CGPoint)second
                          hasSecond:(BOOL)hasSecond
                              event:(TPBDigitizerEvent)event
                               edge:(uint64_t)edge
                              error:(NSError **)error;

/// A hardware button: a HID usage page and usage, pressed or released.
- (BOOL)sendButtonWithPage:(uint64_t)page usage:(uint64_t)usage down:(BOOL)down error:(NSError **)error;

/// A key of the keyboard usage page (0x07), pressed or released.
- (BOOL)sendKeyWithUsage:(uint64_t)usage down:(BOOL)down error:(NSError **)error;

/// Runs `completion` once everything sent before it has been written to the socket.
- (void)flushWithCompletion:(void (NS_SWIFT_SENDABLE ^)(void))completion;

/// Writes what was sent, then closes the connection. Later sends fail with TPBErrorInvalidated.
- (void)invalidate;

@end

// MARK: Messages, for tests

/// The message a digitizer frame becomes, as plain Foundation values.
FOUNDATION_EXPORT NSDictionary<NSString *, id> *TPBDigitizerMessageSummary(CGPoint first, CGPoint second, BOOL hasSecond, TPBDigitizerEvent event, uint64_t edge);
/// The message a button press or release becomes, as plain Foundation values.
FOUNDATION_EXPORT NSDictionary<NSString *, id> *TPBButtonMessageSummary(uint64_t page, uint64_t usage, BOOL down);
/// The message a key press or release becomes, as plain Foundation values.
FOUNDATION_EXPORT NSDictionary<NSString *, id> *TPBKeyMessageSummary(uint64_t usage, BOOL down);

NS_ASSUME_NONNULL_END
