// The view probe: a library Tether inserts into an app it launches on an iOS simulator, so the
// app's live view hierarchy can be read without any SDK in the app. See ../../PROTOCOL.md.
//
// This header is internal to the library. Everything here that touches UIKit or Core Animation
// must run on the main thread; the functions say so.

#import <QuartzCore/QuartzCore.h>
#import <UIKit/UIKit.h>

NS_ASSUME_NONNULL_BEGIN

// MARK: Protocol constants

/// The protocol versions this build of the probe speaks.
extern const NSInteger TVPProtocolMinimum;
extern const NSInteger TVPProtocolMaximum;

// MARK: Errors

/// An error to send to the client: `code` is one of the codes PROTOCOL.md lists.
NSError *TVPMakeError(NSString *code, NSString *message);
/// The protocol error code of an error made by `TVPMakeError`, else "internal".
NSString *TVPErrorCode(NSError *error);

// MARK: Running on the main thread

/// Runs `work` on the main thread and waits for it. Returns NO when the main thread did not start
/// it within `timeout` seconds (the work is then skipped), or did not finish it in a further grace
/// period. Exceptions thrown by `work` are caught and logged.
BOOL TVPRunOnMain(NSTimeInterval timeout, void (^work)(void));
BOOL TVPInsertWebText(UIView *responder, NSString *text, BOOL replace, NSString *_Nullable focus,
                      BOOL prepare, void (^finish)(NSString *status));

// MARK: Object ids (main thread)

/// The id of `object` for this run of the app: assigned the first time the probe meets the object,
/// never reused. Ids are not retained references; a gone object's id stops resolving.
uint64_t TVPIdentify(id object);
/// The object with this id, nil when it never existed or has been deallocated.
id _Nullable TVPLookup(uint64_t identifier);

// MARK: JSON values

/// A JSON number, or NSNull for NaN and infinities (which JSON cannot carry).
id TVPNumber(double value);
NSArray *TVPRectArray(CGRect rect);
NSArray *TVPSizeArray(CGSize size);
NSArray *TVPPointArray(CGPoint point);
/// top, left, bottom, right.
NSArray *TVPInsetsArray(UIEdgeInsets insets);
/// The 16 values of the matrix, row by row (m11, m12, … m44).
NSArray *TVPTransformArray(CATransform3D transform);
/// sRGB red, green, blue and alpha from 0 to 1; nil for no colour or a pattern.
NSArray *_Nullable TVPColorArray(CGColorRef _Nullable color);
/// `color` resolved for `traits` (dynamic colours), as `TVPColorArray`.
NSArray *_Nullable TVPUIColorArray(UIColor *_Nullable color, UITraitCollection *_Nullable traits);
/// `text` cut to at most `limit` characters, with an ellipsis when cut.
NSString *_Nullable TVPTruncated(NSString *_Nullable text, NSUInteger limit);

// MARK: Classes and names

/// The class and its superclasses, nearest first, ending at the root class.
NSArray<NSString *> *TVPClassChain(Class cls);
/// A readable name for a Swift class whose runtime name is mangled (`_TtC7SwiftUI…`), without
/// its module: e.g. `_UIHostingView<ContentView>`. Nil when the name is not mangled Swift.
NSString *_Nullable TVPReadableSwiftName(NSString *runtimeName);
/// The Swift module a runtime class name belongs to, when it says.
NSString *_Nullable TVPSwiftModule(NSString *runtimeName);
/// "hostingView", "platformView" or "content" for classes SwiftUI makes, else nil.
NSString *_Nullable TVPSwiftUIRole(Class cls);

// MARK: Text

/// Whether `object` is a text input set to secure entry (a password field).
BOOL TVPIsSecureTextEntry(id _Nullable object);
/// Whether `view` or one of its superviews is a secure text input. Text inside one is never read.
BOOL TVPIsInsideSecureTextEntry(UIView *view);

// MARK: What the probe serves (main thread)

/// The application state ("active", "inactive", "background") and the main screen's size.
NSDictionary *TVPApplicationSnapshot(void);
/// The hierarchy result of PROTOCOL.md for `params` (maxNodes, maxDepth).
NSDictionary *_Nullable TVPHierarchy(NSDictionary *params, NSError **error);
/// The details result of PROTOCOL.md for the view or layer `identifier`.
NSDictionary *_Nullable TVPDetails(uint64_t identifier, NSError **error);
/// The layer (or the view's layer) at the screen's scale capped so the longer side has at most
/// `maxPixels` pixels. Without `sublayers`, drawn alone; with it, drawn with everything inside it
/// except what a secure text input holds (see `layerImage` in PROTOCOL.md).
UIImage *_Nullable TVPRenderLayer(uint64_t identifier, NSInteger maxPixels, BOOL sublayers, NSError **error);
/// The app's foreground scene as it draws it, windows back to front.
UIImage *_Nullable TVPRenderScreen(NSInteger maxPixels, NSError **error);

// MARK: Encoding (any thread)

/// PNG bytes of `image`, nil when encoding fails.
NSData *_Nullable TVPPNGData(UIImage *image);

NS_ASSUME_NONNULL_END
