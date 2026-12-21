#import "TSBPrivate.h"

#import <AppKit/AppKit.h>
#import <libproc.h>
#import <os/lock.h>
#import <objc/message.h>

// How the host reads an iOS simulator's accessibility tree (the technique Simulator.app and
// facebook/idb use): AccessibilityPlatformTranslation's AXPTranslator turns iOS accessibility
// into macOS NSAccessibility elements. Whenever it needs data from the device it asks its
// "bridge token delegate" for a callback, passing the token the translation object carries; the
// callback forwards the request to CoreSimulator, which asks the app inside the simulator.
//
// The translator calls that callback synchronously on the thread reading the tree, so reads run
// on a private queue and every forwarded request waits on another queue, bounded by a deadline.

// MARK: - Nodes

@interface TSBAXNode ()
@property (nonatomic, readwrite) BOOL webContentStarting;
@property (nonatomic, readwrite) BOOL webContentPending;
@property (nonatomic, readwrite) BOOL partial;
@property (nonatomic, readwrite, copy, nullable) NSString *placeholder;
@property (nonatomic, readwrite) BOOL focused;
@property (nonatomic, readwrite) BOOL verifiedFieldText;
- (instancetype)initWithRole:(nullable NSString *)role subrole:(nullable NSString *)subrole label:(nullable NSString *)label value:(nullable NSString *)value identifier:(nullable NSString *)identifier help:(nullable NSString *)help frame:(CGRect)frame enabled:(BOOL)enabled selected:(BOOL)selected focused:(BOOL)focused pid:(int)pid children:(NSArray<TSBAXNode *> *)children;
@end

static BOOL TSBAXWebContentProcess(int pid) {
    char name[128] = {0};
    return pid > 0 && proc_name(pid, name, sizeof(name)) > 0 && strcmp(name, "com.apple.WebKit.WebContent") == 0;
}

@implementation TSBAXNode

- (BOOL)webContent {
    return TSBAXWebContentProcess(_pid);
}

- (BOOL)inStatusBarRegion {
    return !NSIsEmptyRect(_frame) && NSMinY(_frame) >= 0 && NSMaxY(_frame) <= 60;
}

// A minute tick is not an app replacing its content. A matching label or
// position alone would also match clocks rendered by apps and web pages.
- (BOOL)springBoardClock {
    if (_pid <= 0 || !self.inStatusBarRegion || ![_role isEqual:NSAccessibilityStaticTextRole] ||
        _identifier.length || _children.count || _focused || _selected || !_label.length) return NO;
    if ([_label rangeOfString:@"^[0-9]{1,2}:[0-9]{2}([[:space:]]*[AP]M)?$"
                   options:NSRegularExpressionSearch].location == NSNotFound) return NO;
    char name[128] = {0};
    return proc_name(_pid, name, sizeof(name)) > 0 && strcmp(name, "SpringBoard") == 0;
}

- (instancetype)initWithRole:(NSString *)role subrole:(NSString *)subrole label:(NSString *)label value:(NSString *)value identifier:(NSString *)identifier help:(NSString *)help frame:(CGRect)frame enabled:(BOOL)enabled selected:(BOOL)selected focused:(BOOL)focused pid:(int)pid children:(NSArray<TSBAXNode *> *)children {
    self = [super init];
    if (!self) return nil;
    _role = [role copy];
    _subrole = [subrole copy];
    _label = [label copy];
    _value = [value copy];
    _identifier = [identifier copy];
    _help = [help copy];
    _frame = frame;
    _enabled = enabled;
    _selected = selected;
    _focused = focused;
    _pid = pid;
    _children = [children copy];
    return self;
}

@end

// MARK: - Request routing

@interface TSBAXReadContext : NSObject
@property (nonatomic, strong) id simDevice;
@property (nonatomic) unsigned int displayID;
/// The frontmost interface's size, which hit-test points are in; zero when it is not known.
@property (nonatomic) CGSize interfaceSize;
/// Turns a point upright for the interface into the display's own space, where the simulator
/// hit-tests; nil when the two are the same.
@property (nonatomic, copy, nullable) CGPoint (^nativePoint)(CGPoint);
@property (nonatomic) uint64_t deadline;  // dispatch_time_t
@property (atomic) BOOL timedOut;
/// Answers every request of this read, or nil to ask CoreSimulator.
@property (nonatomic, strong, nullable) TSBAXReader *reader;
/// The reader stopped answering: what this read has is worthless, and it must start over.
@property (nonatomic) BOOL readerFailed;
@property (nonatomic) BOOL samplingIncomplete;
@property (nonatomic, copy, nullable) BOOL (^needsRescan)(void);
/// Limits of the walk this read does, which the reader needs up front.
@property (nonatomic) NSUInteger maxElements;
@property (nonatomic) NSUInteger maxDepth;
/// Nothing more can be learned in this read.
@property (nonatomic, readonly) BOOL ended;
@end

@implementation TSBAXReadContext
- (BOOL)ended {
    return _timedOut || _readerFailed;
}
@end

/// The translator's single bridge token delegate. Routes each token to the device being read.
@interface TSBAXDispatcher : NSObject
@end

@implementation TSBAXDispatcher {
    os_unfair_lock _lock;
    NSMutableDictionary<NSString *, TSBAXReadContext *> *_contexts;
    dispatch_queue_t _responseQueue;
    id _emptyResponse;
}

- (instancetype)init {
    self = [super init];
    if (!self) return nil;
    _lock = OS_UNFAIR_LOCK_INIT;
    _contexts = [NSMutableDictionary dictionary];
    // Never the reading queue: the reader blocks while it waits for these answers.
    _responseQueue = dispatch_queue_create("dev.tether.simulator.accessibility-responses", DISPATCH_QUEUE_CONCURRENT);
    Class responseClass = NSClassFromString(@"AXPTranslatorResponse");
    @try {
        _emptyResponse = [responseClass respondsToSelector:@selector(emptyResponse)] ? [(Class<TSBAXPTranslatorResponseClass>)responseClass emptyResponse] : nil;
    } @catch (NSException *exception) {
        _emptyResponse = nil;
    }
    return self;
}

- (void)setContext:(TSBAXReadContext *)context forToken:(NSString *)token {
    os_unfair_lock_lock(&_lock);
    if (context) {
        _contexts[token] = context;
    } else {
        [_contexts removeObjectForKey:token];
    }
    os_unfair_lock_unlock(&_lock);
}

- (TSBAXReadContext *)contextForToken:(NSString *)token {
    os_unfair_lock_lock(&_lock);
    TSBAXReadContext *context = token ? _contexts[token] : nil;
    os_unfair_lock_unlock(&_lock);
    return context;
}

// AXPTranslationTokenDelegateHelper
- (id)accessibilityTranslationDelegateBridgeCallbackWithToken:(NSString *)token {
    TSBAXReadContext *context = [self contextForToken:token];
    id emptyResponse = _emptyResponse;
    dispatch_queue_t responseQueue = _responseQueue;
    return [^id(id request) {
        if (!context || !request || context.ended) return emptyResponse;
        if (context.reader) {
            id answer = [context.reader answerRequest:request display:context.displayID deadline:context.deadline];
            context.readerFailed = !answer;
            return answer && answer != NSNull.null ? answer : emptyResponse;
        }
        __block id response = nil;
        dispatch_semaphore_t answered = dispatch_semaphore_create(0);
        @try {
            [(id<TSBSimDevice>)context.simDevice sendAccessibilityRequestAsync:request
                                                               completionQueue:responseQueue
                                                             completionHandler:^(id answer) {
                                                                 response = answer;
                                                                 dispatch_semaphore_signal(answered);
                                                             }];
        } @catch (NSException *exception) {
            return emptyResponse;
        }
        CFAbsoluteTime asked = CFAbsoluteTimeGetCurrent();
        long waited = dispatch_semaphore_wait(answered, context.deadline);
        if (getenv("TETHER_SIM_DEBUG") && CFAbsoluteTimeGetCurrent() - asked > 0.2) {
            NSLog(@"[tether-sim] an accessibility request took %.2f s%@", CFAbsoluteTimeGetCurrent() - asked, waited != 0 ? @" and timed out" : @"");
        }
        if (waited != 0) {
            // Later requests of this read return at once instead of each waiting out the clock.
            context.timedOut = YES;
            return emptyResponse;
        }
        return response ?: emptyResponse;
    } copy];
}

- (CGRect)accessibilityTranslationConvertPlatformFrameToSystem:(CGRect)rect withToken:(NSString *)token {
    return rect;
}

- (id)accessibilityTranslationRootParentWithToken:(NSString *)token {
    return nil;
}

@end

// MARK: - Reading

static dispatch_queue_t TSBAXReadQueue(void) {
    static dispatch_queue_t queue;
    static dispatch_once_t once;
    dispatch_once(&once, ^{
        queue = dispatch_queue_create("dev.tether.simulator.accessibility", dispatch_queue_attr_make_with_qos_class(DISPATCH_QUEUE_SERIAL, QOS_CLASS_USER_INITIATED, 0));
    });
    return queue;
}

/// Sets up the shared translator once. Called on the read queue only.
static id TSBAXTranslator(TSBAXDispatcher *_Nullable *_Nullable dispatcherOut, NSError **error) {
    static id translator;
    static TSBAXDispatcher *dispatcher;
    static NSError *setupError;
    if (translator || setupError) {
        if (dispatcherOut) *dispatcherOut = dispatcher;
        if (error && setupError) *error = setupError;
        return translator;
    }
    Class translatorClass = NSClassFromString(@"AXPTranslator");
    NSError *missing = nil;
    if (![translatorClass respondsToSelector:@selector(sharedInstance)] ||
        !TSBRequireInstanceMethods(@"AXPTranslator", @[ @"setBridgeTokenDelegate:", @"setSupportsDelegateTokens:", @"frontmostApplicationWithDisplayId:bridgeDelegateToken:", @"macPlatformElementFromTranslation:" ], &missing) ||
        !TSBRequireInstanceMethods(@"AXPTranslationObject", @[ @"setBridgeDelegateToken:", @"pid" ], &missing) ||
        !TSBRequireInstanceMethods(@"AXPMacPlatformElement", @[ @"translation" ], &missing) ||
        !TSBRequireInstanceMethods(@"SimDevice", @[ @"sendAccessibilityRequestAsync:completionQueue:completionHandler:" ], &missing)) {
        setupError = missing ?: TSBMakeError(TSBErrorAPIMismatch, @"AccessibilityPlatformTranslation's AXPTranslator is missing or changed.", nil);
        if (error) *error = setupError;
        return nil;
    }
    CFAbsoluteTime setupStart = CFAbsoluteTimeGetCurrent();
    @try {
        id instance = [(Class<TSBAXPTranslatorClass>)translatorClass sharedInstance];
        TSBAXDispatcher *newDispatcher = [[TSBAXDispatcher alloc] init];
        [(id<TSBAXPTranslator>)instance setBridgeTokenDelegate:newDispatcher];
        [(id<TSBAXPTranslator>)instance setSupportsDelegateTokens:YES];
        translator = instance;
        dispatcher = newDispatcher;
    } @catch (NSException *exception) {
        setupError = TSBErrorFromException(exception, @"Setting up accessibility translation");
    }
    if (getenv("TETHER_SIM_DEBUG")) NSLog(@"[tether-sim] accessibility translation set up in %.2f s", CFAbsoluteTimeGetCurrent() - setupStart);
    if (dispatcherOut) *dispatcherOut = dispatcher;
    if (error && setupError) *error = setupError;
    return translator;
}

/// A displayable string, or nil. SpringBoard labels itself " ", which is no label at all.
static NSString *_Nullable TSBAXString(id value) {
    NSString *string = nil;
    if ([value isKindOfClass:NSString.class]) string = value;
    else if ([value isKindOfClass:NSAttributedString.class]) string = [value string];
    else if ([value isKindOfClass:NSNumber.class]) return [value stringValue];
    if ([string stringByTrimmingCharactersInSet:NSCharacterSet.whitespaceAndNewlineCharacterSet].length == 0) return nil;
    return string;
}

typedef struct {
    NSUInteger count;
    NSUInteger maxElements;
    NSUInteger maxDepth;
    BOOL truncated;
} TSBAXWalk;

static TSBAXNode *TSBAXMakeNode(NSAccessibilityElement *element, int pid, NSArray<TSBAXNode *> *children);
static BOOL TSBAXIsTextInputRole(NSString *_Nullable role);

static TSBAXNode *TSBAXReadElement(NSAccessibilityElement *element, NSString *token, NSUInteger depth, int pid, TSBAXWalk *walk, TSBAXReadContext *context) {
    walk->count += 1;
    id translation = [(id<TSBAXPMacPlatformElement>)element translation];
    // The translator caches elements; each read must stamp its own token on them.
    [(id<TSBAXPTranslationObject>)translation setBridgeDelegateToken:token];

    NSMutableArray<TSBAXNode *> *children = [NSMutableArray array];
    if (depth >= walk->maxDepth) {
        walk->truncated = YES;
    } else {
        for (id child in element.accessibilityChildren ?: @[]) {
            if (context.ended || walk->count >= walk->maxElements) {
                walk->truncated = YES;
                break;
            }
            if (![child isKindOfClass:NSAccessibilityElement.class] || ![child respondsToSelector:@selector(translation)]) {
                if (getenv("TETHER_SIM_DEBUG")) NSLog(@"[tether-sim] skipped AX child %@", child);
                continue;
            }
            [children addObject:TSBAXReadElement(child, token, depth + 1, pid, walk, context)];
        }
    }
    TSBAXNode *node = TSBAXMakeNode(element, pid, children);
    if (TSBAXIsTextInputRole(node.role)) {
        @try {
            node.focused = element.isAccessibilityFocused;
            if (node.focused && node.enabled && node.identifier.length && pid > 0 && [(id<TSBAXPTranslationObject>)translation pid] == pid &&
                [node.role isEqualToString:NSAccessibilityTextFieldRole] && (!node.subrole || [node.subrole isEqualToString:NSAccessibilitySearchFieldSubrole])) {
                NSInteger count = element.accessibilityNumberOfCharacters;
                if (!node.value.length || [node.value isEqualToString:node.placeholder]) {
                    node.verifiedFieldText = (count == 0 || count == (NSInteger)node.value.length) && element.isAccessibilityFocused;
                } else if (node.value.length < 1000 && count == (NSInteger)node.value.length) {
                    NSString *text = [element accessibilityStringForRange:NSMakeRange(0, node.value.length)];
                    node.verifiedFieldText = [text isEqualToString:node.value] && element.isAccessibilityFocused;
                }
            }
        } @catch (NSException *exception) {
            node.verifiedFieldText = NO;
        }
    }
    return node;
}

static TSBAXNode *TSBAXMakeNode(NSAccessibilityElement *element, int pid, NSArray<TSBAXNode *> *children) {
    NSString *role = TSBAXString(element.accessibilityRole);
    // A field's placeholder, which the translator also gives as the value of an empty field.
    NSString *placeholder = nil;
    if (TSBAXIsTextInputRole(role) && [element respondsToSelector:@selector(accessibilityPlaceholderValue)]) {
        @try {
            placeholder = TSBAXString(element.accessibilityPlaceholderValue);
        } @catch (NSException *exception) {
            placeholder = nil;
        }
    }
    NSString *subrole = TSBAXString(element.accessibilitySubrole);
    NSString *value = TSBAXString(element.accessibilityValue);
    // iOS wheel pickers report a backing row index (e.g. 4998). Their value
    // description is the actual selected row, including its unit and locale.
    CGRect frame = element.accessibilityFrame;
    if ([role isEqual:NSAccessibilitySliderRole] && frame.size.height >= 100 && frame.size.height > frame.size.width) {
        @try {
            NSString *spoken = TSBAXString(element.accessibilityValueDescription);
            if (spoken.length && ![spoken isEqual:value] && [element.accessibilityMinValue isEqual:@0] &&
                [element.accessibilityMaxValue isEqual:@0]) {
                role = @"AXPickerWheel";
                value = spoken;
            }
        } @catch (NSException *exception) {
            // Some accessibility clients expose only the underlying value.
        }
    }
    TSBAXNode *node = [[TSBAXNode alloc] initWithRole:role
                                   subrole:subrole
                                     label:TSBAXString(element.accessibilityLabel)
                                     value:[subrole isEqualToString:NSAccessibilitySecureTextFieldSubrole] ? nil : value
                                identifier:TSBAXString(element.accessibilityIdentifier)
                                      help:TSBAXString(element.accessibilityHelp)
                                     frame:frame
                                   enabled:element.isAccessibilityEnabled
                                  selected:element.isAccessibilitySelected
                                   focused:NO
                                       pid:pid
                                  children:children];
    node.placeholder = placeholder;
    return node;
}

/// Roles of elements that take typed text and may show a placeholder.
static BOOL TSBAXIsTextInputRole(NSString *_Nullable role) {
    return [role isEqualToString:NSAccessibilityTextFieldRole] || [role isEqualToString:NSAccessibilityTextAreaRole] || [role isEqualToString:NSAccessibilityComboBoxRole];
}

static NSString *TSBAXKey(NSString *_Nullable role, NSString *_Nullable label, CGRect frame) {
    return [NSString stringWithFormat:@"%@|%@|%.0f,%.0f,%.0f,%.0f", role ?: @"", label ?: @"", frame.origin.x, frame.origin.y, frame.size.width, frame.size.height];
}

static NSString *TSBAXProcessKey(int pid, NSString *key) {
    return [NSString stringWithFormat:@"%d/%@", pid, key];
}

/// Roles of elements that hold others. One that is listed without children still has them on
/// screen: a segmented control reads as a tab group with no children, although hit tests inside
/// it answer with its segments. Such an element covers nothing, so sampling looks inside it.
static BOOL TSBAXIsContainerRole(NSString *_Nullable role) {
    static NSSet<NSString *> *roles;
    static dispatch_once_t once;
    dispatch_once(&once, ^{
        roles = [NSSet setWithArray:@[ NSAccessibilityTabGroupRole, NSAccessibilityGroupRole, NSAccessibilityRadioGroupRole, NSAccessibilityListRole,
                                       NSAccessibilityScrollAreaRole, NSAccessibilityToolbarRole, NSAccessibilitySplitGroupRole, NSAccessibilityOutlineRole,
                                       NSAccessibilityTableRole, NSAccessibilityLayoutAreaRole, @"AXWebArea" ]];
    });
    return role && [roles containsObject:role];
}

/// How far down the screen the status bar and an inline navigation bar reach, and how far up a
/// tab bar or a bottom toolbar does. Content that scrolls under them keeps its frame in the tree,
/// while what the bars show there (the status items, toolbar buttons, titles and tabs the app's
/// tree may not list) answers the hit tests.
static const CGFloat TSBAXTopBarsReach = 120;
static const CGFloat TSBAXBottomBarsReach = 90;

NSRect TSBAXLeafCover(NSRect frame, CGFloat screenHeight) {
    CGFloat top = MAX(NSMinY(frame), TSBAXTopBarsReach);
    CGFloat bottom = MIN(NSMaxY(frame), screenHeight - TSBAXBottomBarsReach);
    if (bottom <= top) return NSZeroRect;
    return NSMakeRect(NSMinX(frame), top, NSWidth(frame), bottom - top);
}

static void TSBAXCollect(TSBAXNode *node, CGFloat screenArea, CGFloat screenHeight, NSMutableSet<NSString *> *keys, NSMutableArray<NSValue *> *covered) {
    [keys addObject:TSBAXKey(node.role, node.label, node.frame)];
    CGFloat area = node.frame.size.width * node.frame.size.height;
    // Leaves cover their area. Containers do not: web content and remote views hide inside
    // containers whose children the translator does not list.
    if (node.children.count == 0 && !TSBAXIsContainerRole(node.role) && area > 0 && area < screenArea / 4) {
        NSRect cover = TSBAXLeafCover(node.frame, screenHeight);
        if (!NSIsEmptyRect(cover)) [covered addObject:[NSValue valueWithRect:cover]];
    }
    for (TSBAXNode *child in node.children) TSBAXCollect(child, screenArea, screenHeight, keys, covered);
}

/// Hit-test sampling first probes a coarse grid, then a fine grid only inside coarse cells where
/// it found something the tree lacks or another process's element, so screens without remote
/// content stay cheap. Small controls are at least 20 pt tall.
static const CGFloat TSBAXCoarseStep = 60;
static const CGFloat TSBAXFineStep = 20;
/// Most time sampling may add to a read. Each hit test is one round trip into the simulator
/// (about 2 ms on Apple silicon).
static const NSTimeInterval TSBAXSampleBudget = 1.5;
static const NSUInteger TSBAXMaxSampled = 500;

typedef struct {
    __unsafe_unretained id translator;
    __unsafe_unretained NSString *token;
    __unsafe_unretained TSBAXReadContext *context;
    __unsafe_unretained NSMutableSet<NSString *> *keys;
    __unsafe_unretained NSSet<NSString *> *occludedKeys;
    __unsafe_unretained NSMutableArray<NSValue *> *covered;
    __unsafe_unretained NSMutableArray<TSBAXNode *> *found;
    __unsafe_unretained NSMutableDictionary<NSString *, id> *offsets;
    __unsafe_unretained NSMutableDictionary<NSNumber *, NSString *> *unplaced;
    CGFloat screenArea, screenWidth;
    int rootPID;
    CFAbsoluteTime stop;
    NSUInteger probes;
} TSBAXSampler;

static BOOL TSBAXSamplerAtLimit(TSBAXSampler *sampler) {
    return sampler->context.samplingIncomplete || sampler->context.ended ||
        CFAbsoluteTimeGetCurrent() > sampler->stop || sampler->found.count >= TSBAXMaxSampled;
}

static BOOL TSBAXSamplerExhausted(TSBAXSampler *sampler) {
    if (sampler->context.needsRescan && sampler->context.needsRescan()) {
        sampler->context.samplingIncomplete = YES;
    }
    return TSBAXSamplerAtLimit(sampler);
}

/// The element under `point`, as a childless node carrying its process, or nil. `contextOut`
/// receives the window context the element is drawn in, or 0 when the translator does not say.
static TSBAXNode *_Nullable TSBAXHit(id translator, NSString *token, unsigned int displayID, NSPoint point, unsigned *_Nullable contextOut) {
    id hit = [(id<TSBAXPTranslator>)translator objectAtPoint:point displayId:displayID bridgeDelegateToken:token];
    if (!hit) return nil;
    [(id<TSBAXPTranslationObject>)hit setBridgeDelegateToken:token];
    id element = [(id<TSBAXPTranslator>)translator macPlatformElementFromTranslation:hit];
    if (![element isKindOfClass:NSAccessibilityElement.class] || ![element respondsToSelector:@selector(translation)]) return nil;
    // The translator hands back cached elements that may wrap an older translation object.
    [(id<TSBAXPTranslationObject>)[(id<TSBAXPMacPlatformElement>)element translation] setBridgeDelegateToken:token];
    if (contextOut) {
        SEL contextSelector = NSSelectorFromString(@"_windowContextId");
        *contextOut = [element respondsToSelector:contextSelector] ? ((unsigned (*)(id, SEL))objc_msgSend)(element, contextSelector) : 0;
    }
    return TSBAXMakeNode(element, [(id<TSBAXPTranslationObject>)hit pid], @[]);
}

static TSBAXNode *TSBAXWithFrame(TSBAXNode *node, CGRect frame) {
    TSBAXNode *moved = [[TSBAXNode alloc] initWithRole:node.role subrole:node.subrole label:node.label value:node.value identifier:node.identifier help:node.help
                                     frame:frame enabled:node.enabled selected:node.selected focused:node.focused
                                       pid:node.pid children:node.children];
    moved.placeholder = node.placeholder;
    return moved;
}

static TSBAXNode *TSBAXOffset(TSBAXNode *node, CGPoint offset) {
    return TSBAXWithFrame(node, CGRectOffset(node.frame, offset.x, offset.y));
}

/// Elements of one window context tried before its offset is given up on, in one read.
static const NSUInteger TSBAXPlacementAttempts = 3;

/// Hit-tests `point` and places the element on screen. An element another process draws inside
/// the app (the strong password sheet, a Home Screen widget) reports its frame in its own
/// window's space, so it seems to be somewhere it is not. The first such element that can be
/// placed fixes the offset for every element of its window context; `offsets` keeps them per
/// read, with the number of failed attempts for a context not placed yet. When the element
/// stays where it was reported in such a context, `unplacedSpace` names the context, so the
/// element can be moved once a neighbour has placed it.
static TSBAXNode *_Nullable TSBAXHitPlaced(id translator, NSString *token, TSBAXReadContext *context, NSPoint point, NSMutableDictionary<NSString *, id> *offsets, NSString *_Nullable *_Nullable unplacedSpace, CGPoint (^_Nullable nativePoint)(CGPoint)) {
    if (unplacedSpace) *unplacedSpace = nil;
    unsigned contextID = 0;
    unsigned int displayID = context.displayID;
    if (!nativePoint) nativePoint = context.nativePoint;
    TSBAXNode *node = TSBAXHit(translator, token, displayID, nativePoint ? nativePoint(point) : point, &contextID);
    if (!node || node.frame.size.width <= 0 || node.frame.size.height <= 0) return node;
    CGRect upright = [TSBAccessibility uprightFrame:node.frame hitAt:point interfaceSize:context.interfaceSize];
    if (!CGRectEqualToRect(upright, node.frame)) node = TSBAXWithFrame(node, upright);
    NSString *space = [NSString stringWithFormat:@"%d/%u", node.pid, contextID];
    id offset = offsets[space];
    if (![offset isKindOfClass:NSValue.class]) {
        if (NSPointInRect(point, NSInsetRect(node.frame, -2, -2))) return node;
        // A context whose elements could not be placed is tried again with the next of them, a
        // few times: an element whose hit area is not its frame (a heading that answers beyond
        // its text) does not tell where its window is, while its neighbours may.
        NSUInteger attempts = [offset isKindOfClass:NSNumber.class] ? [offset unsignedIntegerValue] : 0;
        if (attempts >= TSBAXPlacementAttempts) return node;
        NSString *key = TSBAXKey(node.role, node.label, node.frame);
        CGPoint found = CGPointZero;
        BOOL placed = [TSBAccessibility placeFrame:node.frame
                                             hitAt:point
                                         elementAt:^BOOL(CGPoint at) {
                                             TSBAXNode *other = TSBAXHit(translator, token, displayID, nativePoint ? nativePoint(at) : at, NULL);
                                             return other && [TSBAXKey(other.role, other.label, other.frame) isEqualToString:key];
                                         }
                                            offset:&found];
        if (getenv("TETHER_SIM_DEBUG")) NSLog(@"[tether-sim] window context %@ placed by %@ \"%@\": %@", space, node.role, node.label, placed ? NSStringFromPoint(found) : @"no");
        if (!placed) {
            offsets[space] = @(attempts + 1);
            if (unplacedSpace) *unplacedSpace = space;
            return node;
        }
        // The search is good to a quarter point; less than that is no offset at all.
        if (fabs(found.x) < 0.25) found.x = 0;
        if (fabs(found.y) < 0.25) found.y = 0;
        offset = [NSValue valueWithPoint:found];
        offsets[space] = offset;
    }
    CGPoint shift = [offset pointValue];
    return CGPointEqualToPoint(shift, CGPointZero) ? node : TSBAXOffset(node, shift);
}

/// Moves elements found before their window context was placed to where they are on screen.
static void TSBAXPlaceLate(NSMutableArray<TSBAXNode *> *found, NSDictionary<NSNumber *, NSString *> *unplaced, NSDictionary<NSString *, id> *offsets) {
    [unplaced enumerateKeysAndObjectsUsingBlock:^(NSNumber *index, NSString *space, BOOL *stop) {
        id offset = offsets[space];
        if (![offset isKindOfClass:NSValue.class] || index.unsignedIntegerValue >= found.count) return;
        CGPoint shift = [offset pointValue];
        if (!CGPointEqualToPoint(shift, CGPointZero)) found[index.unsignedIntegerValue] = TSBAXOffset(found[index.unsignedIntegerValue], shift);
    }];
}

/// The hit cache is indexed by points in the display's native space.
static NSValue *TSBAXHitCachePoint(TSBAXReadContext *context, CGPoint interfacePoint) {
    return [NSValue valueWithPoint:context.nativePoint ? context.nativePoint(interfacePoint) : interfacePoint];
}

/// Asks the reader about every point no known leaf covers, in one message. The loops that follow
/// still decide for themselves which points they look at, in their own order.
static void TSBAXFetchHits(TSBAXReadContext *context, NSArray<NSValue *> *covered, NSArray<NSValue *> *points) {
    if (!context.reader || context.ended) return;
    NSMutableArray<NSValue *> *wanted = [NSMutableArray arrayWithCapacity:points.count];
    for (NSValue *point in points) {
        BOOL known = NO;
        for (NSValue *rect in covered) {
            if ((known = NSPointInRect(point.pointValue, rect.rectValue))) break;
        }
        if (known) continue;
        // The reader answers the hit tests that follow, which ask at native points.
        [wanted addObject:TSBAXHitCachePoint(context, point.pointValue)];
    }
    if (![context.reader fetchHitsAt:wanted display:context.displayID deadline:context.deadline]) context.readerFailed = YES;
}

/// The centre of every cell of `step` in `rect`, as the sampling loops visit them.
static NSArray<NSValue *> *TSBAXGridPoints(NSRect rect, CGFloat step) {
    NSMutableArray<NSValue *> *points = [NSMutableArray array];
    for (CGFloat y = NSMinY(rect) + step / 2; y < NSMaxY(rect); y += step) {
        for (CGFloat x = NSMinX(rect) + step / 2; x < NSMaxX(rect); x += step) [points addObject:[NSValue valueWithPoint:NSMakePoint(x, y)]];
    }
    return points;
}

typedef NS_ENUM(NSInteger, TSBAXSample) {
    TSBAXSampleNothingNew,
    /// An element missing from the tree, or another process's.
    TSBAXSampleWorthACloserLook,
    /// Nothing answered at all.
    TSBAXSampleSilent,
};

/// Hit-tests one point and says what it showed.
static TSBAXSample TSBAXProbePoint(TSBAXSampler *sampler, NSPoint point, TSBAXNode *_Nullable *_Nullable nodeOut) {
    sampler->probes += 1;
    NSString *unplacedSpace = nil;
    TSBAXNode *node = TSBAXHitPlaced(sampler->translator, sampler->token, sampler->context, point, sampler->offsets, &unplacedSpace, nil);
    if (nodeOut) *nodeOut = nil;
    if (!node) return TSBAXSampleSilent;
    NSString *key = TSBAXKey(node.role, node.label, node.frame);
    // A blank part of an overlay can still answer with the leaf behind it. Keep the cell
    // open for nearby probes and don't let the hidden leaf mask what covers it.
    if (sampler->occludedKeys.count && [sampler->occludedKeys containsObject:TSBAXProcessKey(node.pid, key)]) {
        return TSBAXSampleWorthACloserLook;
    }
    if (nodeOut) *nodeOut = node;
    CGFloat area = node.frame.size.width * node.frame.size.height;
    if (area <= 0) return TSBAXSampleNothingNew;
    if (area < sampler->screenArea / 4 && !TSBAXIsContainerRole(node.role)) [sampler->covered addObject:[NSValue valueWithRect:node.frame]];
    BOOL isNew = ![sampler->keys containsObject:key];
    if (isNew) {
        [sampler->keys addObject:key];
        if (unplacedSpace) sampler->unplaced[@(sampler->found.count)] = unplacedSpace;
        [sampler->found addObject:node];
    }
    // WebKit maps whitespace to a nearby text run. Refine the cells touching
    // that run, including lines between two coarse probes. Counting a distant
    // hit in every blank cell can exhaust the budget before the page ends.
    if (isNew) return TSBAXSampleWorthACloserLook;
    if (node.pid == sampler->rootPID) return TSBAXSampleNothingNew;
    CGFloat margin = node.webContent ? TSBAXCoarseStep / 2 : 2;
    return NSPointInRect(point, NSInsetRect(node.frame, -margin, -margin))
        ? TSBAXSampleWorthACloserLook : TSBAXSampleNothingNew;
}

/// Hit-tests one point unless a known leaf covers it, and says what it showed.
static TSBAXSample TSBAXSamplePoint(TSBAXSampler *sampler, NSPoint point) {
    for (NSValue *rect in sampler->covered) {
        if (NSPointInRect(point, rect.rectValue)) return TSBAXSampleNothingNew;
    }
    return TSBAXProbePoint(sampler, point, NULL);
}

/// Whether some element on screen came from a window drawn somewhere other than its own space
/// says, such as a sheet another process presents over the app.
static BOOL TSBAXPlacedRemoteWindow(NSDictionary<NSString *, id> *offsets) {
    for (id offset in offsets.allValues) {
        if ([offset isKindOfClass:NSValue.class] && !CGPointEqualToPoint([offset pointValue], CGPointZero)) return YES;
    }
    return NO;
}

static void TSBAXLeaves(TSBAXNode *node, NSMutableArray<TSBAXNode *> *leaves) {
    if (node.children.count == 0) {
        if (node.frame.size.width > 0 && node.frame.size.height > 0) [leaves addObject:node];
        return;
    }
    for (TSBAXNode *child in node.children) TSBAXLeaves(child, leaves);
}

/// What another process draws over the app at `point`, or nil: Notification Center and other
/// SpringBoard overlays leave the app frontmost as far as accessibility goes.
static TSBAXNode *_Nullable TSBAXForeignIn(TSBAXNode *_Nullable hit, NSPoint point, int rootPID, NSSet<NSString *> *keys) {
    if (!hit || hit.pid == rootPID || hit.pid == 0) return nil;
    if ([keys containsObject:TSBAXKey(hit.role, hit.label, hit.frame)]) return nil;
    // A WebContent hit owns the input even if AX describes text next to it.
    // It can cover a native control that still appears in the app's AX tree.
    return NSPointInRect(point, NSInsetRect(hit.frame, -2, -2)) || hit.webContent ? hit : nil;
}

static TSBAXNode *_Nullable TSBAXForeignAt(id translator, NSString *token, TSBAXReadContext *context, NSPoint point, int rootPID, NSSet<NSString *> *keys, NSMutableDictionary<NSString *, id> *offsets) {
    return TSBAXForeignIn(TSBAXHitPlaced(translator, token, context, point, offsets, NULL, nil), point, rootPID, keys);
}

/// Leaves of the tree hidden behind another process's elements. Five probes decide whether
/// anything foreign is on top at all, so the per-leaf check runs only when it is.
static NSSet<TSBAXNode *> *TSBAXOccludedLeaves(id translator, NSString *token, TSBAXNode *root, CGSize size, NSSet<NSString *> *keys, NSMutableDictionary<NSString *, id> *offsets, TSBAXReadContext *context, CFAbsoluteTime stop, BOOL *hasForeignWindow, BOOL *cutShort) {
    CGFloat w = size.width, h = size.height;
    NSPoint probes[] = { {w / 2, h / 2}, {w / 4, h / 4}, {3 * w / 4, h / 4}, {w / 4, 3 * h / 4}, {3 * w / 4, 3 * h / 4} };
    BOOL foreign = NO, webPageOnTop = NO;
    NSMutableArray<NSValue *> *points = [NSMutableArray array];
    for (size_t i = 0; i < sizeof probes / sizeof probes[0]; i++) [points addObject:[NSValue valueWithPoint:probes[i]]];
    TSBAXFetchHits(context, @[], points);
    for (size_t i = 0; i < sizeof probes / sizeof probes[0] && !webPageOnTop; i++) {
        TSBAXNode *cover = TSBAXForeignAt(translator, token, context, probes[i], root.pid, keys, offsets);
        foreign = foreign || cover != nil;
        webPageOnTop = cover.webContent;
    }
    *hasForeignWindow = foreign;
    if (!foreign) return [NSSet set];
    NSMutableArray<TSBAXNode *> *leaves = [NSMutableArray array];
    TSBAXLeaves(root, leaves);
    NSMutableSet<TSBAXNode *> *occluded = [NSMutableSet set];
    [points removeAllObjects];
    for (TSBAXNode *leaf in leaves) [points addObject:[NSValue valueWithPoint:NSMakePoint(NSMidX(leaf.frame), NSMidY(leaf.frame))]];
    TSBAXFetchHits(context, @[], points);
    for (TSBAXNode *leaf in leaves) {
        if (context.ended || CFAbsoluteTimeGetCurrent() > stop) {
            *cutShort = YES;
            break;
        }
        NSPoint centre = NSMakePoint(NSMidX(leaf.frame), NSMidY(leaf.frame));
        TSBAXNode *hit = TSBAXHitPlaced(translator, token, context, centre, offsets, NULL, nil);
        // A hit test the simulator gave up on says nothing about what is there.
        if (context.ended) {
            *cutShort = YES;
            break;
        }
        TSBAXNode *cover = TSBAXForeignIn(hit, centre, root.pid, keys);
        TSBAXHitAnswer answer = cover ? TSBAXHitAnswerOther : hit ? TSBAXHitAnswerApp : TSBAXHitAnswerNothing;
        if ([TSBAccessibility isElementHiddenWithRole:leaf.role frame:leaf.frame inApp:leaf.pid == root.pid answer:answer
                                           coverFrame:cover ? cover.frame : NSZeroRect coverIsWeb:cover.webContent
                                         webPageOnTop:webPageOnTop screenSize:size]) {
            [occluded addObject:leaf];
        }
    }
    return occluded;
}

/// A copy of `node` without the given leaves.
static TSBAXNode *TSBAXWithout(TSBAXNode *node, NSSet<TSBAXNode *> *removed) {
    if (node.children.count == 0) return node;
    NSMutableArray<TSBAXNode *> *children = [NSMutableArray arrayWithCapacity:node.children.count];
    for (TSBAXNode *child in node.children) {
        if ([removed containsObject:child]) continue;
        [children addObject:TSBAXWithout(child, removed)];
    }
    TSBAXNode *copy = [[TSBAXNode alloc] initWithRole:node.role subrole:node.subrole label:node.label value:node.value identifier:node.identifier help:node.help
                                     frame:node.frame enabled:node.enabled selected:node.selected focused:node.focused pid:node.pid children:children];
    copy.placeholder = node.placeholder;
    copy.verifiedFieldText = node.verifiedFieldText;
    return copy;
}

/// Elements of the app that answer no hit test at their centre, among at most `limit` of them
/// spread over the screen. Those where a web page answers instead go to `covered`. None when the
/// simulator stopped answering meanwhile.
static NSSet<TSBAXNode *> *TSBAXUnansweredLeaves(id translator, NSString *token, TSBAXNode *root, CGSize size, NSMutableDictionary<NSString *, id> *offsets,
                                                 TSBAXReadContext *context, NSUInteger limit, NSMutableSet<TSBAXNode *> *covered) {
    NSMutableArray<TSBAXNode *> *all = [NSMutableArray array];
    TSBAXLeaves(root, all);
    NSRect screen = NSMakeRect(0, 0, size.width, size.height);
    NSArray<TSBAXNode *> *visible = [all objectsAtIndexes:[all indexesOfObjectsPassingTest:^BOOL(TSBAXNode *leaf, NSUInteger index, BOOL *stop) {
        return leaf != root && leaf.pid == root.pid && NSPointInRect(NSMakePoint(NSMidX(leaf.frame), NSMidY(leaf.frame)), screen);
    }]];
    NSUInteger count = MIN(limit, visible.count);
    NSMutableArray<TSBAXNode *> *leaves = [NSMutableArray array];
    NSMutableArray<NSValue *> *points = [NSMutableArray array];
    for (NSUInteger index = 0; index < count; index++) {
        TSBAXNode *leaf = visible[index * visible.count / count];
        [leaves addObject:leaf];
        [points addObject:[NSValue valueWithPoint:NSMakePoint(NSMidX(leaf.frame), NSMidY(leaf.frame))]];
    }
    TSBAXFetchHits(context, @[], points);
    NSMutableSet<TSBAXNode *> *unanswered = [NSMutableSet set], *under = [NSMutableSet set];
    for (NSUInteger index = 0; index < count; index++) {
        TSBAXNode *leaf = leaves[index], *hit = TSBAXHitPlaced(translator, token, context, points[index].pointValue, offsets, NULL, nil);
        if (context.ended) return [NSSet set];
        if (!hit) {
            [unanswered addObject:leaf];
        } else if (hit.webContent && hit.pid != root.pid && !TSBAXIsContainerRole(leaf.role)) {
            [under addObject:leaf];
        }
    }
    [covered unionSet:under];
    return unanswered;
}

@interface TSBAXSamplingPlan ()
@property (nonatomic, copy) uint64_t (^frameVersion)(NSArray<NSValue *> *buttons);
// The display may sample the version while the AX queue replaces these frames.
@property (atomic, copy) NSArray<NSValue *> *buttons;
@property (nonatomic) uint64_t version;
@property (nonatomic) NSTimeInterval expires;
@property (nonatomic, copy) NSArray *layout;
@property (nonatomic, copy) NSArray<NSValue *> *statusFrames;
@property (nonatomic, copy) NSArray<NSString *> *statusRoles;
@property (nonatomic) int statusPID;
@property (nonatomic, copy) uint64_t (^stripVersion)(void);
@property (nonatomic) uint64_t stripHash;
@property (nonatomic) NSTimeInterval stripExpires;
@end

@implementation TSBAXSamplingPlan
- (instancetype)initWithFrameVersion:(uint64_t (^)(NSArray<NSValue *> *))frameVersion stripVersion:(uint64_t (^)(void))stripVersion {
    if ((self = [super init])) {
        _frameVersion = [frameVersion copy];
        _stripVersion = [stripVersion copy];
        _buttons = @[];
    }
    return self;
}

- (uint64_t)currentVersion {
    return self.frameVersion(self.buttons);
}
@end

/// Only flat native screens with an identifiable control qualify. A missing child of
/// a group, text input or web area can be drawn by a different process. Keep no nodes,
/// labels or values from a previous read.
static NSArray *_Nullable TSBAXTargetLayout(TSBAXNode *root, CGSize size) {
    if (root.pid <= 0 || !root.children.count || size.height <= size.width) return nil;
    NSMutableArray *layout = [NSMutableArray arrayWithObjects:@(root.pid), [NSValue valueWithRect:root.frame], nil];
    BOOL hasButton = NO;
    for (TSBAXNode *child in root.children) {
        if (child.children.count || !child.role) return nil;
        if ([child.role isEqual:NSAccessibilityButtonRole]) {
            if (child.identifier.length) hasButton = YES;
        } else if (![child.role isEqual:NSAccessibilityStaticTextRole] && ![child.role isEqual:NSAccessibilityImageRole] &&
                   ![child.role isEqual:NSAccessibilityCheckBoxRole] && ![child.role isEqual:@"AXHeading"] &&
                   !([child.role isEqual:@"AXGenericElement"] && child.identifier.length)) {
            return nil;
        }
        [layout addObject:@[child.role, child.identifier ?: @"", [NSValue valueWithRect:child.frame]]];
    }
    return hasButton ? layout : nil;
}

/// Re-probe every extra from the full scan. A changed or missing item, a different
/// process or a newly placed window means the grid must be searched again.
static NSArray<TSBAXNode *> *_Nullable TSBAXReadStatus(TSBAXSamplingPlan *plan, TSBAXSampler *sampler) {
    NSMutableArray *items = [NSMutableArray array];
    NSMutableSet *keys = [sampler->keys mutableCopy];
    NSMutableDictionary *offsets = [sampler->offsets mutableCopy];
    NSMutableArray<NSValue *> *centers = [NSMutableArray array];
    for (NSValue *value in plan.statusFrames) [centers addObject:[NSValue valueWithPoint:NSMakePoint(NSMidX(value.rectValue), NSMidY(value.rectValue))]];
    TSBAXFetchHits(sampler->context, @[], centers);
    for (NSValue *value in plan.statusFrames) {
        NSRect frame = value.rectValue;
        NSPoint center = NSMakePoint(NSMidX(frame), NSMidY(frame));
        TSBAXNode *item = TSBAXForeignAt(sampler->translator, sampler->token, sampler->context, center, sampler->rootPID, keys, offsets);
        if (!item || item.pid != plan.statusPID || !NSEqualRects(frame, item.frame) || ![item.role isEqual:plan.statusRoles[items.count]] ||
            TSBAXPlacedRemoteWindow(offsets) || TSBAXSamplerAtLimit(sampler)) return nil;
        [keys addObject:TSBAXKey(item.role, item.label, item.frame)];
        [items addObject:item];
    }
    return items;
}

/// The only extras allowed are from one process in the top strip where the status
/// bar is drawn. Anything in the app's content, including WebKit, needs the grid.
static void TSBAXRememberStatus(TSBAXSamplingPlan *plan, uint64_t version, NSArray *layout, TSBAXNode *root, TSBAXSampler *sampler) {
    int pid = sampler->found.firstObject.pid;
    if (pid <= 0 || pid == sampler->rootPID) return;
    NSMutableArray *frames = [NSMutableArray array];
    NSMutableArray *roles = [NSMutableArray array];
    for (TSBAXNode *item in sampler->found) {
        if (item.pid != pid || !item.inStatusBarRegion || !item.role) return;
        [frames addObject:[NSValue valueWithRect:item.frame]];
        [roles addObject:item.role];
    }
    // Include short button rows as well as icons. Keep the mask inside a single
    // native leaf small enough for TSBAXCollect to cover, even on a small display.
    // The next walk must still find the very same controls.
    NSMutableArray *buttons = [NSMutableArray array];
    for (TSBAXNode *child in root.children) {
        if ([child.role isEqual:NSAccessibilityButtonRole] && child.identifier.length &&
            !NSIsEmptyRect(child.frame) && child.frame.size.height <= 64 &&
            child.frame.size.width * child.frame.size.height < sampler->screenArea / 10) {
            [buttons addObject:[NSValue valueWithRect:child.frame]];
        }
    }
    plan.buttons = buttons;
    plan.statusFrames = frames;
    plan.statusRoles = roles;
    plan.statusPID = pid;
    plan.layout = layout;
    // Allow time for an agent to choose a target. A short check never extends this.
    plan.expires = NSProcessInfo.processInfo.systemUptime + 10;
    plan.version = version;
}

/// A newly attached WKWebView can leave no trace in the app tree. Hit tests
/// in its rectangle return nil until WebContent registers its AX connection.
/// Limit the startup hint to children of this app's simulator launchd. Failure
/// to inspect a process must never prevent the regular scan.
typedef NS_ENUM(NSInteger, TSBAXWebPresence) {
    TSBAXWebUnknown, TSBAXWebAbsent, TSBAXWebRunning, TSBAXWebStarting,
};
static TSBAXWebPresence TSBAXWebState(int appPID) {
    struct proc_bsdinfo app = {0};
    if (appPID <= 0 || proc_pidinfo(appPID, PROC_PIDTBSDINFO, 0, &app, sizeof(app)) != sizeof(app) || app.pbi_ppid <= 1) return TSBAXWebUnknown;
    char name[128] = {0};
    if (proc_name(app.pbi_ppid, name, sizeof(name)) <= 0 || strcmp(name, "launchd_sim") != 0) return TSBAXWebUnknown;
    enum { capacity = 1024 };
    pid_t children[capacity] = {0};
    int count = proc_listchildpids(app.pbi_ppid, children, sizeof(children));
    TSBAXWebPresence state = count > 0 && count < capacity ? TSBAXWebAbsent : TSBAXWebUnknown;
    NSTimeInterval cutoff = NSDate.date.timeIntervalSince1970 - 4;
    for (int i = 0; i < count && i < capacity; i++) {
        if (!TSBAXWebContentProcess(children[i])) continue;
        state = TSBAXWebRunning;
        struct proc_bsdinfo web = {0};
        if (proc_pidinfo(children[i], PROC_PIDTBSDINFO, 0, &web, sizeof(web)) == sizeof(web) &&
            web.pbi_ppid == app.pbi_ppid && web.pbi_start_tvsec + web.pbi_start_tvusec / 1e6 >= cutoff) return TSBAXWebStarting;
    }
    return state;
}

static void TSBAXCoarseRows(TSBAXSampler *sampler, CGFloat width, CGFloat fromY, CGFloat toY,
                            NSMutableArray<NSValue *> *interesting, NSMutableArray<NSValue *> *silent) {
    TSBAXFetchHits(sampler->context, sampler->covered, TSBAXGridPoints(NSMakeRect(0, fromY, width, toY - fromY), TSBAXCoarseStep));
    for (CGFloat y = fromY + TSBAXCoarseStep / 2; y < toY && !TSBAXSamplerExhausted(sampler); y += TSBAXCoarseStep) {
        for (CGFloat x = TSBAXCoarseStep / 2; x < width && !TSBAXSamplerExhausted(sampler); x += TSBAXCoarseStep) {
            NSValue *cell = [NSValue valueWithRect:NSMakeRect(x - TSBAXCoarseStep / 2, y - TSBAXCoarseStep / 2, TSBAXCoarseStep, TSBAXCoarseStep)];
            switch (TSBAXSamplePoint(sampler, NSMakePoint(x, y))) {
                case TSBAXSampleWorthACloserLook: [interesting addObject:cell]; break;
                case TSBAXSampleSilent: [silent addObject:cell]; break;
                case TSBAXSampleNothingNew: break;
            }
        }
    }
}

/// Tallest bar at the top of a screen: the status bar beside a Dynamic Island.
static const CGFloat TSBAXBarHeight = 64;

/// Where to look for the rest of the status bar, instead of at every fine point of `cells`.
///
/// The status bar belongs to SpringBoard and answers every hit test in its row with its nearest
/// item, so a fine grid asks it the same few questions again and again, and each is slow. Its
/// element tree says where its items are. That tree only suggests points: what is on screen is
/// still what a hit test there answers. A cell that shows anything else, such as the Dynamic
/// Island, a banner or the app itself, is added to `left` and needs the whole grid.
static NSArray<NSValue *> *TSBAXBarPoints(TSBAXSampler *sampler, NSArray<NSValue *> *cells, NSMutableArray<NSValue *> *left) {
    if (!sampler->context.reader || cells.count == 0 || TSBAXSamplerAtLimit(sampler)) {
        [left addObjectsFromArray:cells];
        return @[];
    }
    NSMutableArray<NSValue *> *centers = [NSMutableArray array];
    for (NSValue *cell in cells) {
        [centers addObject:TSBAXHitCachePoint(sampler->context, NSMakePoint(NSMidX(cell.rectValue), NSMidY(cell.rectValue)))];
    }
    NSArray<NSArray<NSValue *> *> *bars = [sampler->context.reader barsAt:centers height:TSBAXBarHeight deadline:sampler->context.deadline];
    NSMutableArray<NSValue *> *points = [NSMutableArray array];
    for (NSUInteger index = 0; index < cells.count; index++) {
        NSRect cell = cells[index].rectValue;
        NSArray<NSValue *> *frames = index < bars.count ? bars[index] : @[];
        NSRect bar = frames.count > 1 ? frames[0].rectValue : NSZeroRect;
        if (getenv("TETHER_SIM_DEBUG")) NSLog(@"[tether-sim] cell at %.0f: %lu elements of a bar %@", NSMidX(cell), (unsigned long)frames.count, NSStringFromRect(bar));
        // The last row of fine points in the cell must be the bar's as well.
        if (NSIsEmptyRect(bar) || NSMinY(bar) > 0 || NSMinX(bar) > NSMinX(cell) || NSMaxX(bar) < MIN(NSMaxX(cell), sampler->screenWidth) ||
            NSMaxY(bar) < NSMaxY(cell) - TSBAXFineStep / 2) {
            [left addObject:cells[index]];
            continue;
        }
        for (NSValue *frame in frames) {
            NSRect rect = frame.rectValue;
            NSValue *center = [NSValue valueWithPoint:NSMakePoint(NSMidX(rect), NSMidY(rect))];
            if (!NSIsEmptyRect(rect) && ![points containsObject:center]) [points addObject:center];
        }
    }
    [points sortUsingComparator:^NSComparisonResult(NSValue *a, NSValue *b) {
        return a.pointValue.x < b.pointValue.x ? NSOrderedAscending : a.pointValue.x > b.pointValue.x ? NSOrderedDescending : NSOrderedSame;
    }];
    return points;
}

/// Longest walk through the elements of web pages before the grid takes over.
static const NSTimeInterval TSBAXPageBudget = 0.5;

/// Where an element can show when something else answers at its centre. Text that wraps reports one
/// frame around all of its lines, and a link in the middle of it is often at that centre. Its
/// first line reaches the right end of the frame and its last line starts at the left end.
static NSArray<NSValue *> *TSBAXOtherPoints(NSRect frame) {
    CGFloat line = MIN(NSHeight(frame), 22) / 2, side = MIN(NSWidth(frame) / 2, 8);
    CGFloat top = NSMinY(frame) + line, bottom = NSMaxY(frame) - line;
    CGFloat left = NSMinX(frame) + side, right = NSMaxX(frame) - side, quarter = NSWidth(frame) / 4;
    NSPoint points[] = { {right, top}, {left, bottom}, {left, top}, {right, bottom}, {NSMidX(frame) + quarter, top}, {NSMidX(frame) - quarter, bottom},
                         {left, NSMidY(frame)}, {right, NSMidY(frame)} };
    NSMutableArray<NSValue *> *list = [NSMutableArray array];
    for (size_t i = 0; i < sizeof points / sizeof points[0]; i++) {
        NSValue *point = [NSValue valueWithPoint:points[i]];
        if (![list containsObject:point]) [list addObject:point];
    }
    return list;
}

/// Finds what web pages show in `cells` from their own element trees.
///
/// A grid over a page full of text needs hundreds of hit tests. It ran into its limit, and which
/// elements were missing then changed from read to read. The tree of the page says where its
/// elements are, and each is hit-tested there: one that does not answer, because something
/// covers it or a style hides it, is not listed. Returns the cells left for the grid: all of
/// them when the tree could not be read in time, and those where the page answered with an
/// element its tree does not have.
static NSArray<NSValue *> *TSBAXSamplePages(TSBAXSampler *sampler, NSArray<NSValue *> *cells, CGSize size) {
    if (!sampler->context.reader || TSBAXSamplerAtLimit(sampler) || TSBAXPlacedRemoteWindow(sampler->offsets)) return cells;
    NSMutableArray<NSValue *> *pages = [NSMutableArray array], *centers = [NSMutableArray array];
    for (NSValue *cell in cells) {
        NSPoint center = NSMakePoint(NSMidX(cell.rectValue), NSMidY(cell.rectValue));
        TSBAXNode *node = TSBAXHit(sampler->translator, sampler->token, sampler->context.displayID,
                                   sampler->context.nativePoint ? sampler->context.nativePoint(center) : center, NULL);
        if (!node.webContent) continue;
        [pages addObject:cell];
        [centers addObject:TSBAXHitCachePoint(sampler->context, center)];
    }
    if (pages.count == 0) return cells;
    NSRect screen = NSMakeRect(0, 0, size.width, size.height);
    NSArray<NSNumber *> *known = nil;
    NSTimeInterval seconds = MIN(TSBAXPageBudget, sampler->stop - CFAbsoluteTimeGetCurrent());
    NSArray<NSValue *> *leaves = [sampler->context.reader pageLeavesAt:centers area:screen seconds:seconds known:&known deadline:sampler->context.deadline];
    if (!leaves) return cells;

    // A leaf is settled once a hit test inside it answered with an element that reaches as far.
    NSMutableArray<NSValue *> *open = [NSMutableArray array], *first = [NSMutableArray array];
    for (NSValue *leaf in leaves) {
        NSRect shown = NSIntersectionRect(leaf.rectValue, screen);
        if (NSWidth(shown) < 1 || NSHeight(shown) < 1 || [open containsObject:leaf]) continue;
        [open addObject:leaf];
        [first addObject:[NSValue valueWithPoint:NSMakePoint(NSMidX(shown), NSMidY(shown))]];
    }
    TSBAXFetchHits(sampler->context, @[], first);
    NSMutableArray<NSValue *> *unsettled = [NSMutableArray array], *others = [NSMutableArray array];
    for (NSUInteger index = 0; index < open.count && !TSBAXSamplerExhausted(sampler); index++) {
        TSBAXNode *node = nil;
        TSBAXProbePoint(sampler, first[index].pointValue, &node);
        // A toolbar over the middle of a line still leaves its ends on screen.
        if (node.webContent && NSContainsRect(NSInsetRect(node.frame, -1, -1), open[index].rectValue)) continue;
        if (getenv("TETHER_SIM_DEBUG")) NSLog(@"[tether-sim] %@ answered by %@ %@ %@", NSStringFromRect(open[index].rectValue), node.role, node.label, NSStringFromRect(node.frame));
        [unsettled addObject:open[index]];
        [others addObjectsFromArray:TSBAXOtherPoints(NSIntersectionRect(open[index].rectValue, screen))];
    }
    TSBAXFetchHits(sampler->context, @[], others);
    for (NSValue *leaf in unsettled) {
        for (NSValue *point in TSBAXOtherPoints(NSIntersectionRect(leaf.rectValue, screen))) {
            if (TSBAXSamplerExhausted(sampler)) break;
            TSBAXNode *node = nil;
            TSBAXProbePoint(sampler, point.pointValue, &node);
            if (node.webContent && NSContainsRect(NSInsetRect(node.frame, -1, -1), leaf.rectValue)) break;
        }
    }
    NSMutableArray<NSValue *> *left = [cells mutableCopy];
    [pages enumerateObjectsUsingBlock:^(NSValue *cell, NSUInteger index, BOOL *stop) {
        if (known[index].boolValue) [left removeObject:cell];
    }];
    if (getenv("TETHER_SIM_DEBUG")) {
        NSLog(@"[tether-sim] %lu elements of web pages, %lu of them not at their centre, %lu of %lu cells left for the grid", (unsigned long)open.count,
              (unsigned long)unsettled.count, (unsigned long)(left.count + pages.count - cells.count), (unsigned long)pages.count);
    }
    return left;
}

static BOOL TSBAXCanLearnStrip(TSBAXNode *root, NSArray<TSBAXNode *> *items) {
    // A top bar, app-drawn clock or sheet can share the same pixels. Require
    // one real SpringBoard clock and no native child touching that row.
    for (TSBAXNode *child in root.children) {
        if (NSMinY(child.frame) < TSBAXCoarseStep) return NO;
    }
    NSUInteger clocks = 0;
    for (TSBAXNode *item in items) if (item.springBoardClock) clocks++;
    return clocks == 1;
}

/// Elements on screen that the tree walk did not reach: content drawn by other processes (web
/// content, remote view services, SpringBoard's status bar over an app) and children the app
/// does not list. The translator's children never cross a process boundary, but its hit test
/// does, so this hit-tests the parts of the screen that no known leaf covers.
static NSArray<TSBAXNode *> *TSBAXSampleUncovered(id translator, NSString *token, TSBAXNode *_Nonnull *_Nonnull rootInOut, CGSize size, TSBAXReadContext *context, TSBAXSamplingPlan *_Nullable plan, uint64_t version, BOOL recheck) {
    if (![translator respondsToSelector:@selector(objectAtPoint:displayId:bridgeDelegateToken:)]) return @[];
    CFAbsoluteTime start = CFAbsoluteTimeGetCurrent();
    NSMutableSet<NSString *> *keys = [NSMutableSet set];
    NSMutableArray<NSValue *> *covered = [NSMutableArray array];
    NSMutableArray<TSBAXNode *> *found = [NSMutableArray array];
    NSMutableDictionary<NSString *, id> *offsets = [NSMutableDictionary dictionary];
    NSMutableDictionary<NSNumber *, NSString *> *unplaced = [NSMutableDictionary dictionary];
    CGFloat screenArea = size.width * size.height;
    TSBAXCollect(*rootInOut, screenArea, size.height, keys, [NSMutableArray array]);
    BOOL foreign = NO, partial = NO;
    NSSet<TSBAXNode *> *occluded = TSBAXOccludedLeaves(translator, token, *rootInOut, size, keys, offsets, context, start + TSBAXSampleBudget / 2, &foreign, &partial);
    // A page that has just been attached covers the app before it answers, and a small one can sit
    // between the probes above.
    TSBAXWebPresence web = plan && !foreign ? TSBAXWebState((*rootInOut).pid) : TSBAXWebUnknown;
    BOOL webStarting = web == TSBAXWebStarting, pending = NO;
    if (webStarting || web == TSBAXWebRunning) {
        NSMutableSet<TSBAXNode *> *hidden = [NSMutableSet set];
        // A page can also open in a process that has run for a while. That is worth a few hit tests.
        NSSet<TSBAXNode *> *unanswered = TSBAXUnansweredLeaves(translator, token, *rootInOut, size, offsets, context, webStarting ? NSUIntegerMax : 6, hidden);
        pending = unanswered.count >= (webStarting ? 1 : 2);
        // No touch can reach them now, so they are no part of the screen even if the page stays silent.
        if (webStarting) [hidden unionSet:unanswered];
        occluded = hidden;
    }
    __attribute__((objc_precise_lifetime)) NSMutableSet<NSString *> *occludedKeys = [NSMutableSet setWithCapacity:occluded.count];
    if (occluded.count > 0) {
        for (TSBAXNode *node in occluded) {
            [occludedKeys addObject:TSBAXProcessKey(node.pid, TSBAXKey(node.role, node.label, node.frame))];
        }
        // Hidden elements are not on screen; sampling finds what covers them instead.
        *rootInOut = TSBAXWithout(*rootInOut, occluded);
        [keys removeAllObjects];
    }
    TSBAXNode *root = *rootInOut;
    TSBAXCollect(root, screenArea, size.height, keys, covered);
    TSBAXSampler sampler = {
        .translator = translator, .token = token, .context = context, .keys = keys, .occludedKeys = occludedKeys,
        .covered = covered, .found = found, .offsets = offsets, .unplaced = unplaced,
        .screenArea = screenArea, .screenWidth = size.width, .rootPID = root.pid, .stop = start + TSBAXSampleBudget, .probes = 0,
    };
    BOOL stable = version && plan.currentVersion == version;
    NSArray *layout = stable && !foreign && !TSBAXPlacedRemoteWindow(offsets)
        ? TSBAXTargetLayout(root, size) : nil;
    BOOL sameLayout = layout && plan.version && NSProcessInfo.processInfo.systemUptime < plan.expires && [layout isEqual:plan.layout];
    if (sameLayout && recheck && plan.version == version) {
        NSArray *items = nil;
        @try {
            items = TSBAXReadStatus(plan, &sampler);
        } @catch (NSException *exception) {
            // A probe that failed to translate is inconclusive. Still try the grid.
        }
        // Compare the sampled area after probing the status bar. Applying the
        // full-grid frame guard inside those probes would discard live results
        // even for an animation confined to the freshly read native button.
        if (items && plan.currentVersion == version) {
            if (getenv("TETHER_SIM_DEBUG")) NSLog(@"[tether-sim] target rechecked %lu status items", (unsigned long)items.count);
            return items;
        }
    }
    if (recheck && plan && getenv("TETHER_SIM_DEBUG")) {
        NSLog(@"[tether-sim] full target scan (eligible %d)", layout != nil);
    }
    plan.version = 0;
    NSMutableArray<NSValue *> *interesting = [NSMutableArray array];
    NSMutableArray<NSValue *> *silent = [NSMutableArray array];
    // Always search the entire app. On a known native screen defer just the first
    // row. The status probes return fresh AX nodes or we scan that row too, with
    // the same sampler, deadline and WebKit / remote-window handling.
    BOOL deferTop = layout && !occluded.count && plan.stripHash && [layout isEqual:plan.layout] &&
        NSProcessInfo.processInfo.systemUptime < plan.stripExpires && plan.stripVersion() == plan.stripHash;
    TSBAXCoarseRows(&sampler, size.width, deferTop ? TSBAXCoarseStep : 0, size.height, interesting, silent);
    BOOL checkedTop = NO;
    if (deferTop && !TSBAXSamplerExhausted(&sampler)) {
        NSArray *status = nil;
        if (!found.count && !interesting.count && !unplaced.count && !TSBAXPlacedRemoteWindow(offsets) &&
            TSBAXWebState(root.pid) == TSBAXWebAbsent) {
            @try {
                status = TSBAXReadStatus(plan, &sampler);
            } @catch (NSException *exception) {
                // Fall through to the grid on inconclusive translation.
            }
        }
        if (status && plan.stripVersion() == plan.stripHash && plan.currentVersion == version) {
            checkedTop = YES;
            [found addObjectsFromArray:status];
        } else {
            plan.stripHash = 0;
            TSBAXCoarseRows(&sampler, size.width, 0, TSBAXCoarseStep, interesting, silent);
        }
    }
    // A sheet another process presents answers hit tests only on its controls, so its empty
    // parts are silent, and a small control (the sheet's close button) can sit between the
    // coarse points. Silent cells are searched once such a window is known to be on screen; an
    // app answers everywhere it draws, apart from moments like a launch, which this skips.
    if (TSBAXPlacedRemoteWindow(offsets)) [interesting addObjectsFromArray:silent];
    NSMutableArray<NSValue *> *top = [NSMutableArray array];
    for (NSValue *cell in interesting) {
        if (NSMinY(cell.rectValue) == 0 && ![silent containsObject:cell]) [top addObject:cell];
    }
    NSMutableArray<NSValue *> *besideBar = [NSMutableArray array];
    NSArray<NSValue *> *barPoints = TSBAXBarPoints(&sampler, top, besideBar);
    [interesting removeObjectsInArray:top];
    [interesting addObjectsFromArray:besideBar];
    TSBAXFetchHits(context, covered, barPoints);
    for (NSValue *point in barPoints) {
        if (TSBAXSamplerExhausted(&sampler)) break;
        TSBAXSamplePoint(&sampler, point.pointValue);
    }
    if (interesting.count > 0) [interesting setArray:TSBAXSamplePages(&sampler, interesting, size)];
    NSMutableArray<NSValue *> *fine = [NSMutableArray array];
    for (NSValue *cell in interesting) [fine addObjectsFromArray:TSBAXGridPoints(cell.rectValue, TSBAXFineStep)];
    TSBAXFetchHits(context, covered, fine);
    for (NSValue *value in interesting) {
        NSRect cell = value.rectValue;
        for (CGFloat y = NSMinY(cell) + TSBAXFineStep / 2; y < NSMaxY(cell) && !TSBAXSamplerExhausted(&sampler); y += TSBAXFineStep) {
            for (CGFloat x = NSMinX(cell) + TSBAXFineStep / 2; x < NSMaxX(cell) && !TSBAXSamplerExhausted(&sampler); x += TSBAXFineStep) {
                TSBAXSamplePoint(&sampler, NSMakePoint(x, y));
            }
        }
    }
    TSBAXPlaceLate(found, unplaced, offsets);
    context.samplingIncomplete = TSBAXSamplerExhausted(&sampler);
    // A pending web page must not teach a subsequent lookup to skip the grid.
    root.webContentPending = pending;
    root.webContentStarting = !context.samplingIncomplete && !foreign && (pending || (webStarting && silent.count >= 4));
    // A page that began to answer during this read was not seen whole, nor what it covers. The same
    // goes for a page read while the simulator hardly answers: time ran out after a few hit tests.
    BOOL slow = context.samplingIncomplete && CFAbsoluteTimeGetCurrent() > sampler.stop && sampler.probes < TSBAXMaxSampled / 2;
    partial = partial || (slow && occluded.count > 0);
    if ((webStarting && !foreign) || slow) {
        for (TSBAXNode *node in found) partial = partial || (node.webContent && node.pid != root.pid);
    }
    root.partial = partial;
    if (layout && !context.samplingIncomplete && !root.webContentStarting &&
        !unplaced.count && !TSBAXPlacedRemoteWindow(offsets) && plan.currentVersion == version) {
        TSBAXRememberStatus(plan, version, layout, root, &sampler);
        if (!checkedTop) {
            // Only a complete grid teaches the strip. A fast read never extends its lifetime.
            plan.stripHash = plan.version && TSBAXCanLearnStrip(root, found) ? plan.stripVersion() : 0;
            plan.stripExpires = NSProcessInfo.processInfo.systemUptime + 8;
        }
    }
    if (getenv("TETHER_SIM_DEBUG")) {
        if (checkedTop) NSLog(@"[tether-sim] status row rechecked");
        NSLog(@"[tether-sim] %lu hit tests found %lu elements, %lu leaves hidden, in %.3f s%@", (unsigned long)sampler.probes, (unsigned long)found.count,
              (unsigned long)occluded.count, CFAbsoluteTimeGetCurrent() - start, TSBAXSamplerExhausted(&sampler) ? @" (stopped at the limit)" : @"");
    }
    return found;
}

@implementation TSBAccessibility

/// Asks once for the frontmost application. A reader fetches its whole tree along with it.
static id _Nullable TSBAXAskFrontmost(id translator, NSString *token, TSBAXReadContext *context) {
    if (context.reader && ![context.reader fetchTreeOfDisplay:context.displayID maxElements:MAX(context.maxElements, 1) maxDepth:context.maxDepth deadline:context.deadline]) {
        context.readerFailed = YES;
        return nil;
    }
    return [(id<TSBAXPTranslator>)translator frontmostApplicationWithDisplayId:context.displayID bridgeDelegateToken:token];
}

/// Runs a read with the reader when it is free, and from the start without it when there is none or
/// it stopped answering. `body` returns NO when the reader failed and must not have reported a
/// result then. Called on the read queue.
static void TSBAXRunRead(TSBAXReader *_Nullable reader, BOOL (NS_NOESCAPE ^body)(TSBAXReader *_Nullable reader)) {
    if ([reader beginRead]) {
        BOOL done = body(reader);
        [reader endRead];
        if (done) return;
        if (getenv("TETHER_SIM_DEBUG")) NSLog(@"[tether-sim] the reader failed, reading through CoreSimulator");
    }
    (void)body(nil);
}

/// Resolves the frontmost application's translation object on the read queue.
static id _Nullable TSBAXFrontmost(id translator, TSBAXDispatcher *dispatcher, TSBDevice *device, NSString *token, TSBAXReadContext *context, NSError **error) {
    context.simDevice = device.simDevice;
    [dispatcher setContext:context forToken:token];
    id application = TSBAXAskFrontmost(translator, token, context);
    // For checking what a read falls back to when the simulator names no frontmost application.
    BOOL withheld = getenv("TETHER_SIM_AX_NO_FRONTMOST") != NULL;
    if (withheld) application = nil;
    // The first question to a simulator's accessibility service after it boots often comes back
    // empty even though an app is in front; asking again a moment later answers. Retry a few
    // times, within the read's deadline, before reporting that nothing is frontmost.
    for (int attempt = 0; !application && !withheld && !context.ended && attempt < 4; attempt++) {
        if (dispatch_time(DISPATCH_TIME_NOW, (int64_t)(0.25 * NSEC_PER_SEC)) >= context.deadline) break;
        [NSThread sleepForTimeInterval:0.25];
        application = TSBAXAskFrontmost(translator, token, context);
    }
    if (!application) {
        if (error) {
            *error = context.timedOut ? TSBMakeError(TSBErrorTimedOut, @"the simulator's accessibility service", nil)
                                      : TSBMakeError(TSBErrorOperationFailed, TSBNoFrontmostApplication, nil);
        }
        return nil;
    }
    [(id<TSBAXPTranslationObject>)application setBridgeDelegateToken:token];
    return application;
}

/// A root covering the display when the simulator names no application but may answer hit tests.
static TSBAXNode *TSBAXSampleRoot(CGSize size) {
    return [[TSBAXNode alloc] initWithRole:NSAccessibilityApplicationRole subrole:nil label:nil value:nil identifier:nil help:nil
                                    frame:CGRectMake(0, 0, size.width, size.height) enabled:YES selected:NO focused:NO pid:0 children:@[]];
}

+ (void)hitTestDevice:(TSBDevice *)device reader:(TSBAXReader *)reader displayID:(unsigned int)displayID interfacePoint:(CGPoint)point nativePoint:(CGPoint (^)(CGPoint))nativePoint timeout:(NSTimeInterval)timeout completion:(void (^)(TSBAXNode *, NSError *))completion {
    uint64_t deadline = dispatch_time(DISPATCH_TIME_NOW, (int64_t)(timeout * NSEC_PER_SEC));
    dispatch_async(TSBAXReadQueue(), ^{
        TSBAXDispatcher *dispatcher = nil;
        NSError *error = nil;
        id translator = TSBAXTranslator(&dispatcher, &error);
        if (![translator respondsToSelector:@selector(objectAtPoint:displayId:bridgeDelegateToken:)]) {
            completion(nil, error);
            return;
        }
        TSBAXRunRead(reader, ^BOOL(TSBAXReader *usable) {
            NSString *token = [NSUUID UUID].UUIDString;
            NSError *error = nil;
            TSBAXReadContext *context = [[TSBAXReadContext alloc] init];
            context.simDevice = device.simDevice;
            context.displayID = displayID;
            context.deadline = deadline;
            context.reader = usable;
            [dispatcher setContext:context forToken:token];
            TSBAXNode *hit = nil;
            @try {
                if (dispatch_time(DISPATCH_TIME_NOW, 0) < deadline) {
                    hit = TSBAXHitPlaced(translator, token, context, point, [NSMutableDictionary dictionary], NULL, nativePoint);
                }
            } @catch (NSException *exception) {
                error = TSBErrorFromException(exception, @"Hit testing the accessibility element");
            } @finally {
                [dispatcher setContext:nil forToken:token];
            }
            if (context.readerFailed) return NO;
            if (context.timedOut || dispatch_time(DISPATCH_TIME_NOW, 0) >= deadline) error = TSBMakeError(TSBErrorTimedOut, @"the simulator's accessibility service", nil);
            completion(error ? nil : hit, error);
            return YES;
        });
    });
}

+ (void)readTreeOfDevice:(TSBDevice *)device reader:(TSBAXReader *)reader displayID:(unsigned int)displayID timeout:(NSTimeInterval)timeout maxElements:(NSUInteger)maxElements maxDepth:(NSUInteger)maxDepth sampleSize:(CGSize)sampleSize nativePoint:(CGPoint (^)(CGPoint, CGSize))nativePoint samplingPlan:(TSBAXSamplingPlan *)plan recheck:(BOOL)recheck observedVersion:(uint64_t)observedVersion completion:(void (^)(TSBAXNode *, NSArray<TSBAXNode *> *, BOOL, NSError *))completion {
    // The deadline starts now, so time spent queued behind another read counts against it.
    uint64_t deadline = dispatch_time(DISPATCH_TIME_NOW, (int64_t)(timeout * NSEC_PER_SEC));
    dispatch_async(TSBAXReadQueue(), ^{
        TSBAXDispatcher *dispatcher = nil;
        NSError *error = nil;
        id translator = TSBAXTranslator(&dispatcher, &error);
        if (!translator) {
            completion(nil, @[], NO, error);
            return;
        }
        TSBAXRunRead(reader, ^BOOL(TSBAXReader *usable) {
            NSString *token = [NSUUID UUID].UUIDString;
            NSError *error = nil;
            TSBAXReadContext *context = [[TSBAXReadContext alloc] init];
            context.displayID = displayID;
            context.deadline = deadline;
            context.reader = usable;
            context.maxElements = maxElements;
            context.maxDepth = maxDepth;
            TSBAXNode *root = nil;
            // Only a caller committed to a fresh second read supplies a version.
            // Compare the entire display, without excluding an animating button.
            if (plan && observedVersion) {
                context.needsRescan = ^BOOL{ return plan.frameVersion(@[]) != observedVersion; };
            }
            BOOL sampledOnly = NO;
            TSBAXWalk walk = {.count = 0, .maxElements = MAX(maxElements, 1), .maxDepth = maxDepth, .truncated = NO};
            CFAbsoluteTime readStart = CFAbsoluteTimeGetCurrent();
            uint64_t version = plan.currentVersion;
            uint64_t traced = TSBTraceBegin();
            @try {
                id application = TSBAXFrontmost(translator, dispatcher, device, token, context, &error);
                if (getenv("TETHER_SIM_DEBUG")) NSLog(@"[tether-sim] frontmost application after %.2f s%@", CFAbsoluteTimeGetCurrent() - readStart, application ? @"" : @": none");
                if (application) {
                    int pid = [(id<TSBAXPTranslationObject>)application pid];
                    id element = [(id<TSBAXPTranslator>)translator macPlatformElementFromTranslation:application];
                    if ([element isKindOfClass:NSAccessibilityElement.class] && [element respondsToSelector:@selector(translation)]) {
                        root = TSBAXReadElement(element, token, 0, pid, &walk, context);
                    } else {
                        error = TSBMakeError(TSBErrorAPIMismatch, @"AXPTranslator returned an unexpected element type.", nil);
                    }
                }
                if (!application && !context.ended && sampleSize.width > 0 && sampleSize.height > 0) {
                    // Some simulators name no frontmost application although one is on screen and
                    // answers hit tests. An empty root the size of the screen lets the sampling below
                    // find what is there, so the screen can still be read and tapped by label.
                    sampledOnly = YES;
                    root = TSBAXSampleRoot(sampleSize);
                }
            } @catch (NSException *exception) {
                root = nil;
                error = TSBErrorFromException(exception, @"Reading the accessibility tree");
            }
            TSBTraceEnd("accessibility_traversal", traced);
            NSArray<TSBAXNode *> *extras = @[];
            if (root && !context.ended && sampleSize.width > 0 && sampleSize.height > 0) {
                // The application element spans the screen in its interface's orientation, which is
                // the space hit tests use; a landscape app is wide although the display is not.
                CGSize size = root.frame.size.width > 0 && root.frame.size.height > 0 ? root.frame.size : sampleSize;
                context.interfaceSize = size;
                if (nativePoint && !CGSizeEqualToSize(size, sampleSize)) {
                    context.nativePoint = ^CGPoint(CGPoint point) { return nativePoint(point, size); };
                }
                traced = TSBTraceBegin();
                @try {
                    TSBAXNode *visible = root;
                    extras = TSBAXSampleUncovered(translator, token, &visible, size, context, plan, walk.truncated ? 0 : version, recheck);
                    root = visible;
                } @catch (NSException *exception) {
                    plan.version = 0;
                    context.samplingIncomplete = YES;
                    extras = @[];  // sampling only adds to a tree that was already read
                }
                TSBTraceEnd("hit_testing", traced);
            } else {
                plan.version = 0;
            }
            [dispatcher setContext:nil forToken:token];
            if (context.readerFailed) {
                plan.version = 0;
                return NO;
            }
            if (sampledOnly && extras.count == 0) {
                // Hit tests found nothing either: keep the error that says no application answered.
                root = nil;
            } else if (root && context.timedOut && walk.count <= 1) {
                // Nothing beyond the root arrived in time: report the timeout rather than an empty screen.
                root = nil;
                error = TSBMakeError(TSBErrorTimedOut, @"the simulator's accessibility service", nil);
            }
            completion(root, extras, walk.truncated || context.timedOut || context.samplingIncomplete, root ? nil : error);
            return YES;
        });
    });
}

+ (void)readSplitViewOfDevice:(TSBDevice *)device displayID:(unsigned int)displayID springBoardPID:(int)springBoardPID points:(NSArray<NSValue *> *)points timeout:(NSTimeInterval)timeout completion:(void (^)(TSBAXNode *, NSArray<NSNumber *> *, NSError *))completion {
    uint64_t deadline = dispatch_time(DISPATCH_TIME_NOW, (int64_t)(timeout * NSEC_PER_SEC));
    dispatch_async(TSBAXReadQueue(), ^{
        TSBAXDispatcher *dispatcher = nil;
        NSError *error = nil;
        id<TSBAXPTranslator> translator = TSBAXTranslator(&dispatcher, &error);
        if (![translator respondsToSelector:@selector(objectAtPoint:displayId:bridgeDelegateToken:)]) {
            completion(nil, @[], error ?: TSBMakeError(TSBErrorAPIMismatch, @"Accessibility hit testing is unavailable.", nil));
            return;
        }
        NSString *token = [NSUUID UUID].UUIDString;
        TSBAXReadContext *context = [[TSBAXReadContext alloc] init];
        context.simDevice = device.simDevice;
        context.displayID = displayID;
        context.deadline = deadline;
        [dispatcher setContext:context forToken:token];
        NSMutableArray<NSNumber *> *pids = [NSMutableArray array];
        TSBAXNode *root = nil;
        @try {
            for (NSValue *point in points) {
                id<TSBAXPTranslationObject> hit = [translator objectAtPoint:point.pointValue displayId:displayID bridgeDelegateToken:token];
                [hit setBridgeDelegateToken:token];
                [pids addObject:@(hit.pid)];
            }
            if (springBoardPID > 0 && [translator respondsToSelector:@selector(translationApplicationObjectForPid:)]) {
                id<TSBAXPTranslationObject> app = [translator translationApplicationObjectForPid:springBoardPID];
                [app setBridgeDelegateToken:token];
                id element = app ? [translator macPlatformElementFromTranslation:app] : nil;
                if ([element isKindOfClass:NSAccessibilityElement.class] && [element respondsToSelector:@selector(translation)]) {
                    TSBAXWalk walk = {.maxElements = 800, .maxDepth = 40};
                    root = TSBAXReadElement(element, token, 0, springBoardPID, &walk, context);
                }
            }
        } @catch (NSException *exception) {
            error = TSBErrorFromException(exception, @"Reading Split View");
        }
        [dispatcher setContext:nil forToken:token];
        if (context.timedOut) error = TSBMakeError(TSBErrorTimedOut, @"the simulator's Split View layout", nil);
        completion(root, pids, error);
    });
}

+ (BOOL)isElementHiddenWithRole:(NSString *)role frame:(CGRect)frame inApp:(BOOL)inApp answer:(TSBAXHitAnswer)answer
                      coverFrame:(CGRect)coverFrame coverIsWeb:(BOOL)coverIsWeb webPageOnTop:(BOOL)webPageOnTop screenSize:(CGSize)size {
    BOOL container = TSBAXIsContainerRole(role);
    switch (answer) {
    case TSBAXHitAnswerOther:
        // Keep containers hosting remote children (e.g. widgets). Native leaves behind a web
        // page must not mask its grid, even if the returned text fits entirely inside the leaf.
        return (inApp && !container && coverIsWeb) || !CGRectContainsRect(NSInsetRect(frame, -1, -1), coverFrame);
    case TSBAXHitAnswerNothing: {
        // A page drawn over the app answers only where it has elements of its own. Where it has
        // none, nothing at all answers, not even the app's element below it: no touch reaches
        // that element, so it is no part of the screen. Elements outside the screen answer
        // nothing either and are kept.
        CGPoint centre = CGPointMake(CGRectGetMidX(frame), CGRectGetMidY(frame));
        BOOL onScreen = CGRectContainsPoint(CGRectMake(0, 0, size.width, size.height), centre);
        return webPageOnTop && inApp && !container && onScreen;
    }
    case TSBAXHitAnswerApp:
        return NO;
    }
    return NO;
}

+ (CGRect)uprightFrame:(CGRect)frame hitAt:(CGPoint)point interfaceSize:(CGSize)size {
    CGFloat w = size.width, h = size.height;
    // Only a turned interface has a second space, and one that holds the point needs no turn.
    if (w <= h || CGRectIsEmpty(frame) || NSPointInRect(point, NSInsetRect(frame, -2, -2))) return frame;
    // The display's own space is portrait, `h` wide and `w` tall. Either quarter turn may be the
    // one the interface is in; at most one of them puts the element under the point.
    CGRect turns[] = {
        CGRectMake(CGRectGetMinY(frame), h - CGRectGetMaxX(frame), frame.size.height, frame.size.width),
        CGRectMake(w - CGRectGetMaxY(frame), CGRectGetMinX(frame), frame.size.height, frame.size.width),
    };
    CGRect screen = CGRectMake(0, 0, w, h);
    for (size_t i = 0; i < sizeof turns / sizeof turns[0]; i++) {
        if (NSPointInRect(point, NSInsetRect(turns[i], -2, -2)) && CGRectContainsRect(CGRectInset(screen, -1, -1), turns[i])) return turns[i];
    }
    return frame;
}

+ (BOOL)placeFrame:(CGRect)frame hitAt:(CGPoint)point elementAt:(BOOL (NS_NOESCAPE ^)(CGPoint))elementAt offset:(CGPoint *)offset {
    if (CGRectIsEmpty(frame)) return NO;
    // Where the frame says the element is, it is: the frame is right after all, as for web
    // content, whose hit test answers with some element elsewhere on the page.
    if (elementAt(CGPointMake(CGRectGetMidX(frame), CGRectGetMidY(frame)))) {
        if (offset) *offset = CGPointZero;
        return YES;
    }
    // Each edge of the element on screen lies within one size of the hit point. Halving the
    // interval between a point inside the element and one that may be outside finds it to within
    // a quarter point.
    CGFloat (^edge)(CGFloat, CGFloat, BOOL) = ^CGFloat(CGFloat inside, CGFloat outside, BOOL vertical) {
        while (fabs(outside - inside) > 0.25) {
            CGFloat middle = (inside + outside) / 2;
            BOOL hit = elementAt(vertical ? CGPointMake(point.x, middle) : CGPointMake(middle, point.y));
            if (hit) inside = middle; else outside = middle;
        }
        return (inside + outside) / 2;
    };
    CGFloat left = edge(point.x, point.x - frame.size.width, NO);
    CGFloat right = edge(point.x, point.x + frame.size.width, NO);
    CGFloat top = edge(point.y, point.y - frame.size.height, YES);
    CGFloat bottom = edge(point.y, point.y + frame.size.height, YES);
    // The element answers hit tests over exactly its frame's size, or its hit area is something
    // else (larger, clipped by the screen or partly covered) and says nothing about where it is.
    if (fabs((right - left) - frame.size.width) > 1 || fabs((bottom - top) - frame.size.height) > 1) return NO;
    CGPoint found = CGPointMake(left - frame.origin.x, top - frame.origin.y);
    if (!elementAt(CGPointMake(CGRectGetMidX(frame) + found.x, CGRectGetMidY(frame) + found.y))) return NO;
    if (offset) *offset = found;
    return YES;
}

+ (void)frontmostApplicationPIDOfDevice:(TSBDevice *)device displayID:(unsigned int)displayID timeout:(NSTimeInterval)timeout sampleSize:(CGSize)sampleSize completion:(void (^)(int, NSArray<NSNumber *> *, NSError *))completion {
    uint64_t deadline = dispatch_time(DISPATCH_TIME_NOW, (int64_t)(timeout * NSEC_PER_SEC));
    dispatch_async(TSBAXReadQueue(), ^{
        TSBAXDispatcher *dispatcher = nil;
        NSError *error = nil;
        id translator = TSBAXTranslator(&dispatcher, &error);
        if (!translator) {
            completion(0, @[], error);
            return;
        }
        NSString *token = [NSUUID UUID].UUIDString;
        TSBAXReadContext *context = [[TSBAXReadContext alloc] init];
        context.displayID = displayID;
        context.deadline = deadline;
        int pid = 0;
        NSMutableSet<NSNumber *> *sampledPIDs = [NSMutableSet set];
        @try {
            id application = TSBAXFrontmost(translator, dispatcher, device, token, context, &error);
            pid = application ? [(id<TSBAXPTranslationObject>)application pid] : 0;
            if (!application && !context.timedOut && sampleSize.width > 0 && sampleSize.height > 0) {
                TSBAXNode *root = TSBAXSampleRoot(sampleSize);
                NSArray<TSBAXNode *> *samples = TSBAXSampleUncovered(translator, token, &root, sampleSize, context, nil, 0, NO);
                if (context.timedOut) {
                    error = TSBMakeError(TSBErrorTimedOut, @"the simulator's accessibility service", nil);
                } else {
                    for (TSBAXNode *node in samples) {
                        if (node.pid > 0) [sampledPIDs addObject:@(node.pid)];
                    }
                }
            }
        } @catch (NSException *exception) {
            error = TSBErrorFromException(exception, @"Reading the frontmost application");
        }
        [dispatcher setContext:nil forToken:token];
        completion(pid, sampledPIDs.allObjects, pid > 0 || sampledPIDs.count > 0 ? nil : error);
    });
}

@end
