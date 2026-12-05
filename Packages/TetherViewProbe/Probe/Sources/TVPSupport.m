// Shared helpers of the view probe: errors, the main-thread runner, object ids, JSON values,
// class names and the secure-text rule.

#import "TVPProbe.h"

#import <objc/runtime.h>
#import <os/log.h>
#import <stdatomic.h>

const NSInteger TVPProtocolMinimum = 1;
const NSInteger TVPProtocolMaximum = 1;

static NSString *const TVPErrorDomain = @"dev.tether.viewprobe";

os_log_t TVPLog(void);
os_log_t TVPLog(void) {
    static os_log_t log;
    static dispatch_once_t once;
    dispatch_once(&once, ^{ log = os_log_create("dev.tether.viewprobe", "probe"); });
    return log;
}

// MARK: Errors

NSError *TVPMakeError(NSString *code, NSString *message) {
    return [NSError errorWithDomain:TVPErrorDomain code:1 userInfo:@{@"code": code, NSLocalizedDescriptionKey: message}];
}

NSString *TVPErrorCode(NSError *error) {
    NSString *code = error.userInfo[@"code"];
    return [error.domain isEqualToString:TVPErrorDomain] && [code isKindOfClass:NSString.class] ? code : @"internal";
}

// MARK: Running on the main thread

/// The state of one main-thread call, shared by the waiting thread and the block.
@interface TVPMainCall : NSObject {
@public
    atomic_int state;  // 0 waiting to start, 1 started, 2 abandoned by the waiter
}
@property (nonatomic, readonly) dispatch_semaphore_t done;
@end

@implementation TVPMainCall
- (instancetype)init {
    if ((self = [super init])) {
        atomic_init(&state, 0);
        _done = dispatch_semaphore_create(0);
    }
    return self;
}
@end

BOOL TVPRunOnMain(NSTimeInterval timeout, void (^work)(void)) {
    void (^guarded)(void) = ^{
        @try {
            work();
        } @catch (NSException *exception) {
            os_log_error(TVPLog(), "A request raised %{public}@: %{public}@", exception.name, exception.reason);
        }
    };
    if (NSThread.isMainThread) {
        guarded();
        return YES;
    }
    TVPMainCall *call = [TVPMainCall new];
    dispatch_async(dispatch_get_main_queue(), ^{
        int expected = 0;
        if (!atomic_compare_exchange_strong(&call->state, &expected, 1)) return;  // the waiter gave up
        guarded();
        dispatch_semaphore_signal(call.done);
    });
    if (dispatch_semaphore_wait(call.done, dispatch_time(DISPATCH_TIME_NOW, (int64_t)(timeout * NSEC_PER_SEC))) == 0) {
        return YES;
    }
    int expected = 0;
    if (atomic_compare_exchange_strong(&call->state, &expected, 2)) return NO;  // never started: skipped
    // It started just now or is running: the work is bounded, so give it a grace period.
    return dispatch_semaphore_wait(call.done, dispatch_time(DISPATCH_TIME_NOW, (int64_t)(10 * NSEC_PER_SEC))) == 0;
}

// MARK: Object ids

// Both tables are used on the main thread only. Keys of the first and values of the second are
// weak, so the probe never keeps an app object alive.
static NSMapTable *TVPObjectsToIDs;
static NSMapTable *TVPIDsToObjects;
static uint64_t TVPNextID = 1;

static void TVPPrepareTables(void) {
    if (TVPObjectsToIDs) return;
    TVPObjectsToIDs = [[NSMapTable alloc]
        initWithKeyOptions:NSPointerFunctionsWeakMemory | NSPointerFunctionsObjectPointerPersonality
              valueOptions:NSPointerFunctionsStrongMemory
                  capacity:1024];
    TVPIDsToObjects = [[NSMapTable alloc] initWithKeyOptions:NSPointerFunctionsStrongMemory
                                                valueOptions:NSPointerFunctionsWeakMemory
                                                    capacity:1024];
}

/// Drops entries whose object is gone, so the tables do not grow without bound in a long session.
static void TVPPruneTables(void) {
    NSMutableArray *gone = [NSMutableArray array];
    for (NSNumber *key in TVPIDsToObjects) {
        if ([TVPIDsToObjects objectForKey:key] == nil) [gone addObject:key];
    }
    for (NSNumber *key in gone) [TVPIDsToObjects removeObjectForKey:key];
}

uint64_t TVPIdentify(id object) {
    TVPPrepareTables();
    NSNumber *known = [TVPObjectsToIDs objectForKey:object];
    if (known) return known.unsignedLongLongValue;
    uint64_t identifier = TVPNextID++;
    [TVPObjectsToIDs setObject:@(identifier) forKey:object];
    [TVPIDsToObjects setObject:object forKey:@(identifier)];
    if (identifier % 4096 == 0) TVPPruneTables();
    return identifier;
}

id TVPLookup(uint64_t identifier) {
    TVPPrepareTables();
    return [TVPIDsToObjects objectForKey:@(identifier)];
}

// MARK: JSON values

id TVPNumber(double value) {
    return isfinite(value) ? @(value) : (id)NSNull.null;
}

NSArray *TVPRectArray(CGRect rect) {
    return @[TVPNumber(rect.origin.x), TVPNumber(rect.origin.y), TVPNumber(rect.size.width), TVPNumber(rect.size.height)];
}

NSArray *TVPSizeArray(CGSize size) {
    return @[TVPNumber(size.width), TVPNumber(size.height)];
}

NSArray *TVPPointArray(CGPoint point) {
    return @[TVPNumber(point.x), TVPNumber(point.y)];
}

NSArray *TVPInsetsArray(UIEdgeInsets insets) {
    return @[TVPNumber(insets.top), TVPNumber(insets.left), TVPNumber(insets.bottom), TVPNumber(insets.right)];
}

NSArray *TVPTransformArray(CATransform3D t) {
    return @[
        TVPNumber(t.m11), TVPNumber(t.m12), TVPNumber(t.m13), TVPNumber(t.m14),
        TVPNumber(t.m21), TVPNumber(t.m22), TVPNumber(t.m23), TVPNumber(t.m24),
        TVPNumber(t.m31), TVPNumber(t.m32), TVPNumber(t.m33), TVPNumber(t.m34),
        TVPNumber(t.m41), TVPNumber(t.m42), TVPNumber(t.m43), TVPNumber(t.m44),
    ];
}

NSArray *TVPColorArray(CGColorRef color) {
    if (color == NULL) return nil;
    static CGColorSpaceRef sRGB;
    static dispatch_once_t once;
    dispatch_once(&once, ^{ sRGB = CGColorSpaceCreateWithName(kCGColorSpaceSRGB); });
    CGColorRef converted = CGColorCreateCopyByMatchingToColorSpace(sRGB, kCGRenderingIntentDefault, color, NULL);
    if (converted == NULL) return nil;  // a pattern, or a colour space that cannot be matched
    NSArray *result = nil;
    if (CGColorGetNumberOfComponents(converted) == 4) {
        const CGFloat *c = CGColorGetComponents(converted);
        result = @[TVPNumber(c[0]), TVPNumber(c[1]), TVPNumber(c[2]), TVPNumber(c[3])];
    }
    CGColorRelease(converted);
    return result;
}

NSArray *TVPUIColorArray(UIColor *color, UITraitCollection *traits) {
    if (color == nil) return nil;
    UIColor *resolved = traits ? [color resolvedColorWithTraitCollection:traits] : color;
    return TVPColorArray(resolved.CGColor);
}

NSString *TVPTruncated(NSString *text, NSUInteger limit) {
    if (![text isKindOfClass:NSString.class] || text.length == 0) return nil;
    if (text.length <= limit) return text;
    NSRange range = [text rangeOfComposedCharacterSequencesForRange:NSMakeRange(0, limit)];
    return [[text substringWithRange:range] stringByAppendingString:@"…"];
}

// MARK: Classes and names

NSArray<NSString *> *TVPClassChain(Class cls) {
    static NSMutableDictionary<NSString *, NSArray<NSString *> *> *cache;
    if (!cache) cache = [NSMutableDictionary dictionary];
    NSString *key = NSStringFromClass(cls);
    NSArray *cached = cache[key];
    if (cached) return cached;
    NSMutableArray *chain = [NSMutableArray array];
    for (Class current = cls; current != Nil && chain.count < 64; current = class_getSuperclass(current)) {
        [chain addObject:NSStringFromClass(current)];
    }
    cache[key] = chain;
    return chain;
}

// Runtime names of Swift classes that Objective-C sees use Swift's older mangling, e.g.
// `_TtC7Fixture11ProfileView` or `_TtGC7SwiftUI14_UIHostingViewV7Fixture11ContentView_`.
// This reads the common shapes (nested, private and extension-scoped classes, generic arguments,
// back references to modules and types named earlier, a few standard types) to give a readable
// name; anything it does not understand is shown as "…" rather than guessed.

typedef struct {
    const char *cursor;
    const char *end;
    /// Modules ("m:" prefix) and types ("t:" prefix) in the order they appeared, for `S_`, `S0_`…
    __unsafe_unretained NSMutableArray<NSString *> *substitutions;
} TVPMangledReader;

static NSString *TVPReadIdentifier(TVPMangledReader *r) {
    if (r->cursor < r->end && *r->cursor == 'X') return nil;  // punycode: not handled
    NSUInteger length = 0;
    const char *start = r->cursor;
    while (r->cursor < r->end && *r->cursor >= '0' && *r->cursor <= '9' && length < 100000) {
        length = length * 10 + (NSUInteger)(*r->cursor - '0');
        r->cursor++;
    }
    if (r->cursor == start || length == 0 || (NSUInteger)(r->end - r->cursor) < length) return nil;
    NSString *identifier = [[NSString alloc] initWithBytes:r->cursor length:length encoding:NSUTF8StringEncoding];
    r->cursor += length;
    return identifier;
}

/// A declaration's name, skipping the discriminator of a private declaration (`P33_…`).
static NSString *TVPReadDeclarationName(TVPMangledReader *r) {
    if (r->cursor < r->end && *r->cursor == 'P') {
        r->cursor++;
        if (!TVPReadIdentifier(r)) return nil;
    }
    return TVPReadIdentifier(r);
}

/// Whether a back reference (`S_`, `S0_`, `S12_`) starts here.
static BOOL TVPAtSubstitution(TVPMangledReader *r) {
    if (r->cursor + 1 >= r->end || r->cursor[0] != 'S') return NO;
    char next = r->cursor[1];
    return next == '_' || (next >= '0' && next <= '9');
}

/// Reads a back reference: "m:Module" or "t:Type", or nil.
static NSString *TVPReadSubstitution(TVPMangledReader *r) {
    r->cursor++;  // 'S'
    NSUInteger index = 0;
    if (*r->cursor == '_') {
        r->cursor++;
    } else {
        NSUInteger number = 0;
        while (r->cursor < r->end && *r->cursor >= '0' && *r->cursor <= '9' && number < 100000) {
            number = number * 10 + (NSUInteger)(*r->cursor - '0');
            r->cursor++;
        }
        if (r->cursor >= r->end || *r->cursor != '_') return nil;
        r->cursor++;
        index = number + 1;
    }
    return index < r->substitutions.count ? r->substitutions[index] : nil;
}

static NSString *TVPReadType(TVPMangledReader *r, NSString **module, NSInteger depth);

/// A context: a module, an extension, or an enclosing type. Returns its module through
/// `module` and appends enclosing type names to `names`.
static BOOL TVPReadContext(TVPMangledReader *r, NSString **module, NSMutableArray *names, NSInteger depth) {
    if (r->cursor >= r->end || depth > 8) return NO;
    char c = *r->cursor;
    if (c == 's') {
        r->cursor++;
        if (module) *module = @"Swift";
        return YES;
    }
    if (c == 'S' && r->cursor + 1 < r->end && r->cursor[1] == 'o') {
        r->cursor += 2;
        if (module) *module = @"__C";
        return YES;
    }
    if (TVPAtSubstitution(r)) {
        NSString *entry = TVPReadSubstitution(r);
        if ([entry hasPrefix:@"m:"]) {
            if (module) *module = [entry substringFromIndex:2];
            return YES;
        }
        if ([entry hasPrefix:@"t:"]) {
            [names addObject:[entry substringFromIndex:2]];
            return YES;
        }
        return NO;
    }
    if (c >= '0' && c <= '9') {
        NSString *name = TVPReadIdentifier(r);
        if (!name) return NO;
        [r->substitutions addObject:[@"m:" stringByAppendingString:name]];
        if (module) *module = name;
        return YES;
    }
    if (c == 'C' || c == 'V' || c == 'O' || c == 'G') {
        // An enclosing type, possibly generic: `NavigationStackHostingController<AnyView>.HostingView`.
        NSString *enclosing = TVPReadType(r, module, depth + 1);
        if (!enclosing) return NO;
        [names addObject:enclosing];
        return YES;
    }
    if (c == 'E') {
        // An extension: the module that declares it, then the type it extends, e.g.
        // `E5UIKitCSo11UIStackView` for a type nested in UIKit's extension of UIStackView.
        r->cursor++;
        NSString *extensionModule = nil;
        if (!TVPReadContext(r, &extensionModule, nil, depth + 1) || !extensionModule) return NO;
        NSString *extendedModule = nil;
        if (!TVPReadContext(r, &extendedModule, names, depth + 1)) return NO;
        if (module) *module = extensionModule;
        return YES;
    }
    return NO;
}

/// Standard types with a short form, `Si` for Int and so on.
static NSString *TVPStandardType(char c) {
    switch (c) {
        case 'i': return @"Int";
        case 'u': return @"UInt";
        case 'b': return @"Bool";
        case 'S': return @"String";
        case 'd': return @"Double";
        case 'f': return @"Float";
        case 'a': return @"Array";
        case 'q': return @"Optional";
        default: return nil;
    }
}

static NSString *TVPReadType(TVPMangledReader *r, NSString **module, NSInteger depth) {
    if (r->cursor >= r->end || depth > 8) return nil;
    char c = *r->cursor;
    if (c == 'C' || c == 'V' || c == 'O') {
        r->cursor++;
        NSMutableArray *names = [NSMutableArray array];
        if (!TVPReadContext(r, module, names, depth + 1)) return nil;
        NSString *name = TVPReadDeclarationName(r);
        if (!name) return nil;
        [names addObject:name];
        NSString *full = [names componentsJoinedByString:@"."];
        [r->substitutions addObject:[@"t:" stringByAppendingString:full]];
        return full;
    }
    if (TVPAtSubstitution(r)) {
        NSString *entry = TVPReadSubstitution(r);
        return [entry hasPrefix:@"t:"] ? [entry substringFromIndex:2] : nil;
    }
    if (c == 'S' && r->cursor + 1 < r->end) {
        NSString *standard = TVPStandardType(r->cursor[1]);
        if (standard) {
            r->cursor += 2;
            if (module) *module = @"Swift";
            return standard;
        }
        return nil;
    }
    if (c == 'G') {
        r->cursor++;
        NSString *base = TVPReadType(r, module, depth + 1);
        if (!base) return nil;
        NSMutableArray *arguments = [NSMutableArray array];
        while (r->cursor < r->end && *r->cursor != '_') {
            NSString *argument = TVPReadType(r, NULL, depth + 1);
            if (!argument) {
                // Something this reader does not know: name the base type and stop.
                r->cursor = r->end;
                return [base stringByAppendingString:@"<…>"];
            }
            [arguments addObject:argument];
        }
        if (r->cursor < r->end) r->cursor++;  // the closing '_'
        return [NSString stringWithFormat:@"%@<%@>", base, [arguments componentsJoinedByString:@", "]];
    }
    return nil;
}

static NSString *TVPParseSwiftName(NSString *runtimeName, NSString **module) {
    if (![runtimeName hasPrefix:@"_Tt"]) return nil;
    const char *utf8 = runtimeName.UTF8String;
    NSMutableArray *substitutions = [NSMutableArray array];
    TVPMangledReader reader = {utf8 + 3, utf8 + strlen(utf8), substitutions};
    NSString *name = TVPReadType(&reader, module, 0);
    // A name that does not end where the runtime name does was not understood.
    return name && (reader.cursor == reader.end || [name hasSuffix:@"<…>"]) ? name : nil;
}

NSString *TVPReadableSwiftName(NSString *runtimeName) {
    NSString *parsed = TVPParseSwiftName(runtimeName, NULL);
    if (parsed) return parsed;
    // `Module.Name` (a plain Swift class): drop the module.
    NSRange dot = [runtimeName rangeOfString:@"."];
    if (dot.location != NSNotFound && dot.location > 0 && ![runtimeName hasPrefix:@"_"]) {
        return [runtimeName substringFromIndex:NSMaxRange(dot)];
    }
    return nil;
}

NSString *TVPSwiftModule(NSString *runtimeName) {
    NSString *module = nil;
    if (TVPParseSwiftName(runtimeName, &module)) return module;
    NSRange dot = [runtimeName rangeOfString:@"."];
    if (dot.location != NSNotFound && dot.location > 0 && ![runtimeName hasPrefix:@"_"]) {
        return [runtimeName substringToIndex:dot.location];
    }
    return nil;
}

NSString *TVPSwiftUIRole(Class cls) {
    static NSMutableDictionary<NSString *, id> *cache;
    if (!cache) cache = [NSMutableDictionary dictionary];
    NSString *key = NSStringFromClass(cls);
    id cached = cache[key];
    if (cached) return cached == NSNull.null ? nil : cached;
    NSString *role = nil;
    for (NSString *name in TVPClassChain(cls)) {
        NSString *module = TVPSwiftModule(name);
        if (![module isEqualToString:@"SwiftUI"]) continue;
        NSString *readable = TVPReadableSwiftName(name) ?: name;
        if ([readable containsString:@"HostingView"]) {
            role = @"hostingView";
            break;
        }
        if ([readable containsString:@"PlatformView"]) {
            role = @"platformView";
            break;
        }
        if (!role) role = @"content";
    }
    cache[key] = role ?: (id)NSNull.null;
    return role;
}

// MARK: Text

BOOL TVPIsSecureTextEntry(id object) {
    if (object == nil || ![object respondsToSelector:@selector(isSecureTextEntry)]) return NO;
    if (![object conformsToProtocol:@protocol(UITextInputTraits)]) return NO;
    return [(id<UITextInputTraits>)object isSecureTextEntry];
}

BOOL TVPIsInsideSecureTextEntry(UIView *view) {
    NSInteger steps = 0;
    for (UIView *current = view; current != nil && steps < 512; current = current.superview, steps++) {
        if (TVPIsSecureTextEntry(current)) return YES;
    }
    return NO;
}
