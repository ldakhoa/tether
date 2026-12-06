#import "TSBPrivate.h"

#import <AppKit/AppKit.h>
#import <os/lock.h>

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
- (instancetype)initWithRole:(nullable NSString *)role subrole:(nullable NSString *)subrole label:(nullable NSString *)label value:(nullable NSString *)value identifier:(nullable NSString *)identifier help:(nullable NSString *)help frame:(CGRect)frame enabled:(BOOL)enabled selected:(BOOL)selected focused:(BOOL)focused pid:(int)pid children:(NSArray<TSBAXNode *> *)children;
@end

@implementation TSBAXNode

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
@property (nonatomic) uint64_t deadline;  // dispatch_time_t
@property (atomic) BOOL timedOut;
@end

@implementation TSBAXReadContext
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
        if (!context || !request || context.timedOut) return emptyResponse;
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
        long waited = dispatch_semaphore_wait(answered, context.deadline);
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
            if (context.timedOut || walk->count >= walk->maxElements) {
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
    return TSBAXMakeNode(element, pid, children);
}

static TSBAXNode *TSBAXMakeNode(NSAccessibilityElement *element, int pid, NSArray<TSBAXNode *> *children) {
    return [[TSBAXNode alloc] initWithRole:TSBAXString(element.accessibilityRole)
                                   subrole:TSBAXString(element.accessibilitySubrole)
                                     label:TSBAXString(element.accessibilityLabel)
                                     value:TSBAXString(element.accessibilityValue)
                                identifier:TSBAXString(element.accessibilityIdentifier)
                                      help:TSBAXString(element.accessibilityHelp)
                                     frame:element.accessibilityFrame
                                   enabled:element.isAccessibilityEnabled
                                  selected:element.isAccessibilitySelected
                                   focused:NO
                                       pid:pid
                                  children:children];
}

static NSString *TSBAXKey(NSString *_Nullable role, NSString *_Nullable label, CGRect frame) {
    return [NSString stringWithFormat:@"%@|%@|%.0f,%.0f,%.0f,%.0f", role ?: @"", label ?: @"", frame.origin.x, frame.origin.y, frame.size.width, frame.size.height];
}

static void TSBAXCollect(TSBAXNode *node, CGFloat screenArea, NSMutableSet<NSString *> *keys, NSMutableArray<NSValue *> *covered) {
    [keys addObject:TSBAXKey(node.role, node.label, node.frame)];
    CGFloat area = node.frame.size.width * node.frame.size.height;
    // Leaves cover their area. Containers do not: web content and remote views hide inside
    // containers whose children the translator does not list.
    if (node.children.count == 0 && area > 0 && area < screenArea / 4) {
        [covered addObject:[NSValue valueWithRect:node.frame]];
    }
    for (TSBAXNode *child in node.children) TSBAXCollect(child, screenArea, keys, covered);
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
    __unsafe_unretained NSMutableArray<NSValue *> *covered;
    __unsafe_unretained NSMutableArray<TSBAXNode *> *found;
    CGFloat screenArea;
    int rootPID;
    CFAbsoluteTime stop;
    NSUInteger probes;
} TSBAXSampler;

static BOOL TSBAXSamplerExhausted(TSBAXSampler *sampler) {
    return sampler->context.timedOut || CFAbsoluteTimeGetCurrent() > sampler->stop || sampler->found.count >= TSBAXMaxSampled;
}

/// The element under `point`, as a childless node carrying its process, or nil.
static TSBAXNode *_Nullable TSBAXHit(id translator, NSString *token, NSPoint point) {
    id hit = [(id<TSBAXPTranslator>)translator objectAtPoint:point displayId:0 bridgeDelegateToken:token];
    if (!hit) return nil;
    [(id<TSBAXPTranslationObject>)hit setBridgeDelegateToken:token];
    id element = [(id<TSBAXPTranslator>)translator macPlatformElementFromTranslation:hit];
    if (![element isKindOfClass:NSAccessibilityElement.class] || ![element respondsToSelector:@selector(translation)]) return nil;
    // The translator hands back cached elements that may wrap an older translation object.
    [(id<TSBAXPTranslationObject>)[(id<TSBAXPMacPlatformElement>)element translation] setBridgeDelegateToken:token];
    return TSBAXMakeNode(element, [(id<TSBAXPTranslationObject>)hit pid], @[]);
}

/// Hit-tests one point unless a known leaf covers it. Returns YES when the point showed
/// something worth a closer look: an element missing from the tree, or another process's.
static BOOL TSBAXSamplePoint(TSBAXSampler *sampler, NSPoint point) {
    for (NSValue *rect in sampler->covered) {
        if (NSPointInRect(point, rect.rectValue)) return NO;
    }
    sampler->probes += 1;
    TSBAXNode *node = TSBAXHit(sampler->translator, sampler->token, point);
    if (!node) return NO;
    CGFloat area = node.frame.size.width * node.frame.size.height;
    if (area <= 0) return NO;
    if (area < sampler->screenArea / 4) [sampler->covered addObject:[NSValue valueWithRect:node.frame]];
    NSString *key = TSBAXKey(node.role, node.label, node.frame);
    BOOL isNew = ![sampler->keys containsObject:key];
    if (isNew) {
        [sampler->keys addObject:key];
        [sampler->found addObject:node];
    }
    // Over empty parts of web content the hit test answers with some element elsewhere on the
    // page, so a known element only marks the cell when it is at the point itself.
    BOOL atPoint = NSPointInRect(point, NSInsetRect(node.frame, -2, -2));
    return isNew || (atPoint && node.pid != sampler->rootPID);
}

static void TSBAXLeaves(TSBAXNode *node, NSMutableArray<TSBAXNode *> *leaves) {
    if (node.children.count == 0) {
        if (node.frame.size.width > 0 && node.frame.size.height > 0) [leaves addObject:node];
        return;
    }
    for (TSBAXNode *child in node.children) TSBAXLeaves(child, leaves);
}

/// Something another process draws over the app is in the way at `point`: Notification Center
/// and other SpringBoard overlays leave the app frontmost as far as accessibility goes.
static BOOL TSBAXForeignAt(id translator, NSString *token, NSPoint point, int rootPID, NSSet<NSString *> *keys) {
    TSBAXNode *hit = TSBAXHit(translator, token, point);
    if (!hit || hit.pid == rootPID || hit.pid == 0) return NO;
    if ([keys containsObject:TSBAXKey(hit.role, hit.label, hit.frame)]) return NO;
    return NSPointInRect(point, NSInsetRect(hit.frame, -2, -2));
}

/// Leaves of the tree hidden behind another process's elements. Five probes decide whether
/// anything foreign is on top at all, so the per-leaf check runs only when it is.
static NSSet<TSBAXNode *> *TSBAXOccludedLeaves(id translator, NSString *token, TSBAXNode *root, CGSize size, NSSet<NSString *> *keys, TSBAXReadContext *context, CFAbsoluteTime stop) {
    CGFloat w = size.width, h = size.height;
    NSPoint probes[] = { {w / 2, h / 2}, {w / 4, h / 4}, {3 * w / 4, h / 4}, {w / 4, 3 * h / 4}, {3 * w / 4, 3 * h / 4} };
    BOOL foreign = NO;
    for (size_t i = 0; i < sizeof probes / sizeof probes[0] && !foreign; i++) {
        foreign = TSBAXForeignAt(translator, token, probes[i], root.pid, keys);
    }
    if (!foreign) return [NSSet set];
    NSMutableArray<TSBAXNode *> *leaves = [NSMutableArray array];
    TSBAXLeaves(root, leaves);
    NSMutableSet<TSBAXNode *> *occluded = [NSMutableSet set];
    for (TSBAXNode *leaf in leaves) {
        if (context.timedOut || CFAbsoluteTimeGetCurrent() > stop) break;
        NSPoint centre = NSMakePoint(NSMidX(leaf.frame), NSMidY(leaf.frame));
        if (TSBAXForeignAt(translator, token, centre, root.pid, keys)) [occluded addObject:leaf];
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
    return [[TSBAXNode alloc] initWithRole:node.role subrole:node.subrole label:node.label value:node.value identifier:node.identifier help:node.help
                                     frame:node.frame enabled:node.enabled selected:node.selected focused:node.focused pid:node.pid children:children];
}

/// Elements on screen that the tree walk did not reach: content drawn by other processes (web
/// content, remote view services, SpringBoard's status bar over an app) and children the app
/// does not list. The translator's children never cross a process boundary, but its hit test
/// does, so this hit-tests the parts of the screen that no known leaf covers.
static NSArray<TSBAXNode *> *TSBAXSampleUncovered(id translator, NSString *token, TSBAXNode *_Nonnull *_Nonnull rootInOut, CGSize size, TSBAXReadContext *context) {
    if (![translator respondsToSelector:@selector(objectAtPoint:displayId:bridgeDelegateToken:)]) return @[];
    CFAbsoluteTime start = CFAbsoluteTimeGetCurrent();
    NSMutableSet<NSString *> *keys = [NSMutableSet set];
    NSMutableArray<NSValue *> *covered = [NSMutableArray array];
    NSMutableArray<TSBAXNode *> *found = [NSMutableArray array];
    CGFloat screenArea = size.width * size.height;
    TSBAXCollect(*rootInOut, screenArea, keys, [NSMutableArray array]);
    NSSet<TSBAXNode *> *occluded = TSBAXOccludedLeaves(translator, token, *rootInOut, size, keys, context, start + TSBAXSampleBudget / 2);
    if (occluded.count > 0) {
        // Hidden elements are not on screen; sampling finds what covers them instead.
        *rootInOut = TSBAXWithout(*rootInOut, occluded);
        [keys removeAllObjects];
    }
    TSBAXNode *root = *rootInOut;
    TSBAXCollect(root, screenArea, keys, covered);
    TSBAXSampler sampler = {
        .translator = translator, .token = token, .context = context, .keys = keys, .covered = covered, .found = found,
        .screenArea = screenArea, .rootPID = root.pid, .stop = start + TSBAXSampleBudget, .probes = 0,
    };
    NSMutableArray<NSValue *> *interesting = [NSMutableArray array];
    for (CGFloat y = TSBAXCoarseStep / 2; y < size.height && !TSBAXSamplerExhausted(&sampler); y += TSBAXCoarseStep) {
        for (CGFloat x = TSBAXCoarseStep / 2; x < size.width && !TSBAXSamplerExhausted(&sampler); x += TSBAXCoarseStep) {
            if (TSBAXSamplePoint(&sampler, NSMakePoint(x, y))) {
                [interesting addObject:[NSValue valueWithRect:NSMakeRect(x - TSBAXCoarseStep / 2, y - TSBAXCoarseStep / 2, TSBAXCoarseStep, TSBAXCoarseStep)]];
            }
        }
    }
    for (NSValue *value in interesting) {
        NSRect cell = value.rectValue;
        for (CGFloat y = NSMinY(cell) + TSBAXFineStep / 2; y < NSMaxY(cell) && !TSBAXSamplerExhausted(&sampler); y += TSBAXFineStep) {
            for (CGFloat x = NSMinX(cell) + TSBAXFineStep / 2; x < NSMaxX(cell) && !TSBAXSamplerExhausted(&sampler); x += TSBAXFineStep) {
                TSBAXSamplePoint(&sampler, NSMakePoint(x, y));
            }
        }
    }
    if (getenv("TETHER_SIM_DEBUG")) {
        NSLog(@"[tether-sim] %lu hit tests found %lu elements, %lu leaves hidden, in %.3f s%@", (unsigned long)sampler.probes, (unsigned long)found.count,
              (unsigned long)occluded.count, CFAbsoluteTimeGetCurrent() - start, TSBAXSamplerExhausted(&sampler) ? @" (stopped at the limit)" : @"");
    }
    return found;
}

@implementation TSBAccessibility

/// Resolves the frontmost application's translation object on the read queue.
static id _Nullable TSBAXFrontmost(id translator, TSBAXDispatcher *dispatcher, TSBDevice *device, NSString *token, TSBAXReadContext *context, NSError **error) {
    context.simDevice = device.simDevice;
    [dispatcher setContext:context forToken:token];
    id application = [(id<TSBAXPTranslator>)translator frontmostApplicationWithDisplayId:0 bridgeDelegateToken:token];
    // The first question to a simulator's accessibility service after it boots often comes back
    // empty even though an app is in front; asking again a moment later answers. Retry a few
    // times, within the read's deadline, before reporting that nothing is frontmost.
    for (int attempt = 0; !application && !context.timedOut && attempt < 4; attempt++) {
        if (dispatch_time(DISPATCH_TIME_NOW, (int64_t)(0.25 * NSEC_PER_SEC)) >= context.deadline) break;
        [NSThread sleepForTimeInterval:0.25];
        application = [(id<TSBAXPTranslator>)translator frontmostApplicationWithDisplayId:0 bridgeDelegateToken:token];
    }
    if (!application) {
        if (error) {
            *error = context.timedOut ? TSBMakeError(TSBErrorTimedOut, @"the simulator's accessibility service", nil)
                                      : TSBMakeError(TSBErrorOperationFailed, @"The simulator did not report a frontmost application. Is it still starting up?", nil);
        }
        return nil;
    }
    [(id<TSBAXPTranslationObject>)application setBridgeDelegateToken:token];
    return application;
}

+ (void)readTreeOfDevice:(TSBDevice *)device timeout:(NSTimeInterval)timeout maxElements:(NSUInteger)maxElements maxDepth:(NSUInteger)maxDepth sampleSize:(CGSize)sampleSize completion:(void (^)(TSBAXNode *, NSArray<TSBAXNode *> *, BOOL, NSError *))completion {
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
        NSString *token = [NSUUID UUID].UUIDString;
        TSBAXReadContext *context = [[TSBAXReadContext alloc] init];
        context.deadline = deadline;
        TSBAXNode *root = nil;
        TSBAXWalk walk = {.count = 0, .maxElements = MAX(maxElements, 1), .maxDepth = maxDepth, .truncated = NO};
        @try {
            id application = TSBAXFrontmost(translator, dispatcher, device, token, context, &error);
            if (application) {
                int pid = [(id<TSBAXPTranslationObject>)application pid];
                id element = [(id<TSBAXPTranslator>)translator macPlatformElementFromTranslation:application];
                if ([element isKindOfClass:NSAccessibilityElement.class] && [element respondsToSelector:@selector(translation)]) {
                    root = TSBAXReadElement(element, token, 0, pid, &walk, context);
                } else {
                    error = TSBMakeError(TSBErrorAPIMismatch, @"AXPTranslator returned an unexpected element type.", nil);
                }
            }
        } @catch (NSException *exception) {
            root = nil;
            error = TSBErrorFromException(exception, @"Reading the accessibility tree");
        }
        NSArray<TSBAXNode *> *extras = @[];
        if (root && !context.timedOut && sampleSize.width > 0 && sampleSize.height > 0) {
            // The application element spans the screen in its interface's orientation, which is
            // the space hit tests use; a landscape app is wide although the display is not.
            CGSize size = root.frame.size.width > 0 && root.frame.size.height > 0 ? root.frame.size : sampleSize;
            @try {
                TSBAXNode *visible = root;
                extras = TSBAXSampleUncovered(translator, token, &visible, size, context);
                root = visible;
            } @catch (NSException *exception) {
                extras = @[];  // sampling only adds to a tree that was already read
            }
        }
        [dispatcher setContext:nil forToken:token];
        if (root && context.timedOut && walk.count <= 1) {
            // Nothing beyond the root arrived in time: report the timeout rather than an empty screen.
            root = nil;
            error = TSBMakeError(TSBErrorTimedOut, @"the simulator's accessibility service", nil);
        }
        completion(root, extras, walk.truncated || context.timedOut, root ? nil : error);
    });
}

+ (void)frontmostApplicationPIDOfDevice:(TSBDevice *)device timeout:(NSTimeInterval)timeout completion:(void (^)(int, NSError *))completion {
    uint64_t deadline = dispatch_time(DISPATCH_TIME_NOW, (int64_t)(timeout * NSEC_PER_SEC));
    dispatch_async(TSBAXReadQueue(), ^{
        TSBAXDispatcher *dispatcher = nil;
        NSError *error = nil;
        id translator = TSBAXTranslator(&dispatcher, &error);
        if (!translator) {
            completion(0, error);
            return;
        }
        NSString *token = [NSUUID UUID].UUIDString;
        TSBAXReadContext *context = [[TSBAXReadContext alloc] init];
        context.deadline = deadline;
        int pid = 0;
        @try {
            id application = TSBAXFrontmost(translator, dispatcher, device, token, context, &error);
            pid = application ? [(id<TSBAXPTranslationObject>)application pid] : 0;
        } @catch (NSException *exception) {
            error = TSBErrorFromException(exception, @"Reading the frontmost application");
        }
        [dispatcher setContext:nil forToken:token];
        completion(pid, pid > 0 ? nil : error);
    });
}

@end
