// Reading the view tree: every window of every connected scene, back to front, as views and the
// layers that have no view, in the order Core Animation draws them.

#import "TVPProbe.h"

static const NSInteger TVPDefaultMaxNodes = 10000;
static const NSInteger TVPHardMaxNodes = 50000;
static const NSInteger TVPDefaultMaxDepth = 200;
static const NSInteger TVPHardMaxDepth = 400;
static const NSUInteger TVPTextLimit = 300;
/// Accessibility elements read per SwiftUI hosting view, and how deep into their containers.
static const NSInteger TVPMaxAccessibilityElements = 300;
static const NSInteger TVPMaxAccessibilityDepth = 8;

static NSString *TVPStateName(UIApplicationState state) {
    switch (state) {
        case UIApplicationStateActive: return @"active";
        case UIApplicationStateInactive: return @"inactive";
        case UIApplicationStateBackground: return @"background";
    }
    return @"unknown";
}

static UIApplication *TVPApplication(void) {
    return UIApplication.sharedApplication;  // nil in a process that has no application
}

NSDictionary *TVPApplicationSnapshot(void) {
    NSMutableDictionary *snapshot = [NSMutableDictionary dictionary];
    UIApplication *application = TVPApplication();
    snapshot[@"state"] = application ? TVPStateName(application.applicationState) : @"unknown";
    UIWindowScene *scene = nil;
    for (UIScene *candidate in application.connectedScenes) {
        if ([candidate isKindOfClass:UIWindowScene.class]) {
            scene = (UIWindowScene *)candidate;
            if (candidate.activationState == UISceneActivationStateForegroundActive) break;
        }
    }
    if (scene) {
        UIScreen *screen = scene.screen;
        snapshot[@"screen"] = @{
            @"width": TVPNumber(screen.bounds.size.width),
            @"height": TVPNumber(screen.bounds.size.height),
            @"scale": TVPNumber(screen.scale),
        };
    }
    return snapshot;
}

static NSString *TVPSceneStateName(UISceneActivationState state) {
    switch (state) {
        case UISceneActivationStateForegroundActive: return @"foregroundActive";
        case UISceneActivationStateForegroundInactive: return @"foregroundInactive";
        case UISceneActivationStateBackground: return @"background";
        case UISceneActivationStateUnattached: return @"unattached";
    }
    return @"unknown";
}

/// Windows of every connected scene, back to front: by window level, then in the scene's order.
static NSArray<UIWindow *> *TVPWindowsBackToFront(UIApplication *application) {
    NSMutableArray<UIWindow *> *windows = [NSMutableArray array];
    for (UIScene *scene in application.connectedScenes) {
        if (![scene isKindOfClass:UIWindowScene.class]) continue;
        [windows addObjectsFromArray:((UIWindowScene *)scene).windows];
    }
    NSMutableArray *indexed = [NSMutableArray array];
    [windows enumerateObjectsUsingBlock:^(UIWindow *window, NSUInteger index, BOOL *stop) { [indexed addObject:@[window, @(index)]]; }];
    [indexed sortWithOptions:NSSortStable usingComparator:^NSComparisonResult(NSArray *a, NSArray *b) {
        UIWindowLevel left = ((UIWindow *)a[0]).windowLevel, right = ((UIWindow *)b[0]).windowLevel;
        return left < right ? NSOrderedAscending : left > right ? NSOrderedDescending : NSOrderedSame;
    }];
    NSMutableArray *sorted = [NSMutableArray array];
    for (NSArray *pair in indexed) [sorted addObject:pair[0]];
    return sorted;
}

/// The text a person would recognise a view by. Nil for secure text inputs and what is in them.
static void TVPAddText(UIView *view, BOOL insideSecure, NSMutableDictionary *node) {
    if (insideSecure) return;
    if ([view isKindOfClass:UILabel.class]) {
        UILabel *label = (UILabel *)view;
        node[@"text"] = TVPTruncated(label.text ?: label.attributedText.string, TVPTextLimit);
    } else if ([view isKindOfClass:UIButton.class]) {
        UIButton *button = (UIButton *)view;
        NSString *title = button.currentTitle ?: button.currentAttributedTitle.string;
        if (!title) title = button.configuration.title ?: button.configuration.attributedTitle.description;
        node[@"text"] = TVPTruncated(title, TVPTextLimit);
    } else if ([view isKindOfClass:UITextField.class]) {
        UITextField *field = (UITextField *)view;
        node[@"text"] = TVPTruncated(field.text, TVPTextLimit);
        node[@"placeholder"] = TVPTruncated(field.placeholder ?: field.attributedPlaceholder.string, TVPTextLimit);
    } else if ([view isKindOfClass:UITextView.class]) {
        node[@"text"] = TVPTruncated(((UITextView *)view).text, TVPTextLimit);
    } else if ([view isKindOfClass:UISegmentedControl.class]) {
        UISegmentedControl *control = (UISegmentedControl *)view;
        NSMutableArray *titles = [NSMutableArray array];
        for (NSUInteger index = 0; index < control.numberOfSegments && index < 20; index++) {
            NSString *title = [control titleForSegmentAtIndex:index];
            if (title) [titles addObject:title];
        }
        node[@"text"] = TVPTruncated([titles componentsJoinedByString:@" | "], TVPTextLimit);
    }
}

/// A node's frame in its parent node's coordinate space, which is the parent layer's: the layer
/// tree is what is walked, and a view's layer is not always a direct sublayer of its superview's
/// (UIKit wraps some views' layers in a container layer of its own). Equal to the frame for
/// ordinary layers; the bounding box when the layer is transformed, as a frame is.
static CGRect TVPFrameInParent(CALayer *layer) {
    CALayer *superlayer = layer.superlayer;
    if (!superlayer) return layer.frame;
    CGRect rect = [superlayer convertRect:layer.bounds fromLayer:layer];
    if (!isfinite(rect.origin.x) || !isfinite(rect.origin.y) || !isfinite(rect.size.width) || !isfinite(rect.size.height)) {
        return layer.frame;
    }
    return rect;
}

/// Walks one read of the tree. Used on the main thread only, for one request.
@interface TVPWalker : NSObject
@property (nonatomic) NSInteger maxNodes;
@property (nonatomic) NSInteger maxDepth;
@property (nonatomic) NSInteger count;
@property (nonatomic) BOOL truncated;
/// View controllers by the view they own.
@property (nonatomic, strong) NSMapTable<UIView *, UIViewController *> *controllers;
@end

@implementation TVPWalker

- (instancetype)init {
    if ((self = [super init])) {
        _controllers = [NSMapTable mapTableWithKeyOptions:NSPointerFunctionsWeakMemory | NSPointerFunctionsObjectPointerPersonality
                                             valueOptions:NSPointerFunctionsWeakMemory];
    }
    return self;
}

- (void)collectControllersFrom:(UIViewController *)controller visited:(NSHashTable *)visited {
    if (!controller || [visited containsObject:controller] || visited.count > 2000) return;
    [visited addObject:controller];
    if (controller.isViewLoaded) [self.controllers setObject:controller forKey:controller.view];
    for (UIViewController *child in controller.childViewControllers) [self collectControllersFrom:child visited:visited];
    UIViewController *presented = controller.presentedViewController;
    if (presented.presentingViewController == controller) [self collectControllersFrom:presented visited:visited];
}

- (void)addCommonFieldsOfLayer:(CALayer *)layer to:(NSMutableDictionary *)node {
    Class cls = layer.class;
    NSString *name = NSStringFromClass(cls);
    node[@"layerID"] = @(TVPIdentify(layer));
    if (!node[@"className"]) {
        node[@"className"] = name;
        node[@"classChain"] = TVPClassChain(cls);
        NSString *readable = TVPReadableSwiftName(name);
        if (readable) node[@"displayName"] = readable;
        NSString *role = TVPSwiftUIRole(cls);
        if (role) node[@"swiftUI"] = role;
    }
    node[@"bounds"] = TVPRectArray(layer.bounds);
    if (!CATransform3DIsIdentity(layer.transform)) node[@"transform"] = TVPTransformArray(layer.transform);
}

- (NSMutableDictionary *)nodeForLayer:(CALayer *)layer depth:(NSInteger)depth insideSecure:(BOOL)insideSecure {
    self.count++;
    NSMutableDictionary *node = [NSMutableDictionary dictionary];
    node[@"id"] = @(TVPIdentify(layer));
    node[@"kind"] = @"layer";
    [self addCommonFieldsOfLayer:layer to:node];
    node[@"frame"] = TVPRectArray(TVPFrameInParent(layer));
    node[@"hidden"] = @(layer.hidden);
    node[@"alpha"] = TVPNumber(layer.opacity);
    node[@"clipsToBounds"] = @(layer.masksToBounds);
    NSArray *color = TVPColorArray(layer.backgroundColor);
    if (color) node[@"backgroundColor"] = color;
    if (!insideSecure && [layer isKindOfClass:CATextLayer.class]) {
        id string = ((CATextLayer *)layer).string;
        NSString *text = [string isKindOfClass:NSAttributedString.class] ? [string string] : string;
        node[@"text"] = TVPTruncated([text isKindOfClass:NSString.class] ? text : nil, TVPTextLimit);
    }
    node[@"children"] = [self childrenOfLayer:layer depth:depth insideSecure:insideSecure];
    return node;
}

- (NSMutableDictionary *)nodeForView:(UIView *)view depth:(NSInteger)depth insideSecure:(BOOL)insideSecure {
    self.count++;
    NSMutableDictionary *node = [NSMutableDictionary dictionary];
    Class cls = view.class;
    NSString *name = NSStringFromClass(cls);
    node[@"id"] = @(TVPIdentify(view));
    node[@"kind"] = @"view";
    node[@"className"] = name;
    node[@"classChain"] = TVPClassChain(cls);
    NSString *readable = TVPReadableSwiftName(name);
    if (readable) node[@"displayName"] = readable;
    NSString *role = TVPSwiftUIRole(cls);
    if (role) node[@"swiftUI"] = role;
    [self addCommonFieldsOfLayer:view.layer to:node];
    // A window's frame is in screen coordinates; any other view's is in its parent node's.
    node[@"frame"] = TVPRectArray([view isKindOfClass:UIWindow.class] ? view.frame : TVPFrameInParent(view.layer));
    node[@"hidden"] = @(view.hidden);
    node[@"alpha"] = TVPNumber(view.alpha);
    node[@"clipsToBounds"] = @(view.clipsToBounds);
    NSArray *color = TVPUIColorArray(view.backgroundColor, view.traitCollection);
    if (color) node[@"backgroundColor"] = color;
    UIViewController *controller = [self.controllers objectForKey:view];
    if (controller) {
        NSString *controllerClass = NSStringFromClass(controller.class);
        NSMutableDictionary *reference = [@{@"id": @(TVPIdentify(controller)), @"className": controllerClass} mutableCopy];
        NSString *readableController = TVPReadableSwiftName(controllerClass);
        if (readableController) reference[@"displayName"] = readableController;
        node[@"viewController"] = reference;
    }
    BOOL secure = insideSecure || TVPIsSecureTextEntry(view);
    if (TVPIsSecureTextEntry(view)) node[@"secureTextEntry"] = @YES;
    TVPAddText(view, secure, node);
    NSString *identifier = view.accessibilityIdentifier;
    if (identifier.length) node[@"accessibilityIdentifier"] = TVPTruncated(identifier, TVPTextLimit);
    NSString *label = view.accessibilityLabel;
    if (label.length && !secure) node[@"accessibilityLabel"] = TVPTruncated(label, TVPTextLimit);
    if ([view isKindOfClass:UIWindow.class]) {
        UIWindow *window = (UIWindow *)view;
        NSMutableDictionary *info = [NSMutableDictionary dictionary];
        info[@"isKey"] = @(window.isKeyWindow);
        info[@"level"] = TVPNumber(window.windowLevel);
        if (window.windowScene) {
            info[@"sceneState"] = TVPSceneStateName(window.windowScene.activationState);
            if (window.windowScene.title.length) info[@"sceneTitle"] = window.windowScene.title;
        }
        node[@"window"] = info;
    }
    if ([role isEqualToString:@"hostingView"] && !secure) {
        NSArray *elements = [self accessibilityElementsOf:view];
        if (elements.count) node[@"accessibilityElements"] = elements;
    }
    node[@"children"] = [self childrenOfLayer:view.layer depth:depth insideSecure:secure];
    return node;
}

- (NSArray *)childrenOfLayer:(CALayer *)layer depth:(NSInteger)depth insideSecure:(BOOL)insideSecure {
    NSMutableArray *children = [NSMutableArray array];
    NSArray<CALayer *> *sublayers = [layer.sublayers copy];
    if (sublayers.count == 0) return children;
    if (depth >= self.maxDepth) {
        self.truncated = YES;
        return children;
    }
    for (CALayer *sublayer in sublayers) {
        if (self.count >= self.maxNodes) {
            self.truncated = YES;
            break;
        }
        id delegate = sublayer.delegate;
        if ([delegate isKindOfClass:UIView.class] && ((UIView *)delegate).layer == sublayer) {
            [children addObject:[self nodeForView:delegate depth:depth + 1 insideSecure:insideSecure]];
        } else {
            [children addObject:[self nodeForLayer:sublayer depth:depth + 1 insideSecure:insideSecure]];
        }
    }
    return children;
}

/// What SwiftUI tells accessibility about the content of a hosting view: SwiftUI draws text and
/// shapes into layers, so these elements (public UIAccessibility API) are where its labels are.
- (NSArray *)accessibilityElementsOf:(UIView *)view {
    NSMutableArray *result = [NSMutableArray array];
    [self appendAccessibilityElementsOf:view into:result depth:0];
    return result;
}

- (void)appendAccessibilityElementsOf:(id)container into:(NSMutableArray *)result depth:(NSInteger)depth {
    if (depth > TVPMaxAccessibilityDepth) return;
    NSArray *elements = nil;
    @try {
        elements = [container accessibilityElements];
        if (!elements) {
            NSInteger count = [container accessibilityElementCount];
            if (count > 0 && count != NSNotFound) {
                NSMutableArray *collected = [NSMutableArray array];
                for (NSInteger index = 0; index < count && index < TVPMaxAccessibilityElements; index++) {
                    id element = [container accessibilityElementAtIndex:index];
                    if (element) [collected addObject:element];
                }
                elements = collected;
            }
        }
    } @catch (NSException *exception) {
        return;
    }
    for (id element in elements) {
        if (result.count >= TVPMaxAccessibilityElements) return;
        if ([element isKindOfClass:UIView.class]) continue;  // views appear in the tree already
        if ([element respondsToSelector:@selector(isAccessibilityElement)] && [element isAccessibilityElement]) {
            NSMutableDictionary *entry = [NSMutableDictionary dictionary];
            entry[@"id"] = @(TVPIdentify(element));
            entry[@"className"] = NSStringFromClass([element class]);
            NSString *label = [element accessibilityLabel];
            if (label.length) entry[@"label"] = TVPTruncated(label, TVPTextLimit);
            NSString *identifier = [element respondsToSelector:@selector(accessibilityIdentifier)] ? [element accessibilityIdentifier] : nil;
            if (identifier.length) entry[@"identifier"] = TVPTruncated(identifier, TVPTextLimit);
            entry[@"traits"] = @([element accessibilityTraits]);
            // In screen coordinates, as UIAccessibility reports it.
            entry[@"frame"] = TVPRectArray([element accessibilityFrame]);
            [result addObject:entry];
        }
        [self appendAccessibilityElementsOf:element into:result depth:depth + 1];
    }
}

@end

NSDictionary *TVPHierarchy(NSDictionary *params, NSError **error) {
    UIApplication *application = TVPApplication();
    if (!application) {
        if (error) *error = TVPMakeError(@"noApplication", @"This process has no UIApplication.");
        return nil;
    }
    TVPWalker *walker = [TVPWalker new];
    id maxNodes = params[@"maxNodes"], maxDepth = params[@"maxDepth"];
    walker.maxNodes = MIN(MAX([maxNodes isKindOfClass:NSNumber.class] ? [maxNodes integerValue] : TVPDefaultMaxNodes, 1), TVPHardMaxNodes);
    walker.maxDepth = MIN(MAX([maxDepth isKindOfClass:NSNumber.class] ? [maxDepth integerValue] : TVPDefaultMaxDepth, 1), TVPHardMaxDepth);
    NSArray<UIWindow *> *windows = TVPWindowsBackToFront(application);
    NSHashTable *visited = [NSHashTable weakObjectsHashTable];
    for (UIWindow *window in windows) [walker collectControllersFrom:window.rootViewController visited:visited];
    NSMutableArray *nodes = [NSMutableArray array];
    for (UIWindow *window in windows) {
        if (walker.count >= walker.maxNodes) {
            walker.truncated = YES;
            break;
        }
        [nodes addObject:[walker nodeForView:window depth:0 insideSecure:NO]];
    }
    NSMutableDictionary *result = [TVPApplicationSnapshot() mutableCopy];
    result[@"windows"] = nodes;
    result[@"nodeCount"] = @(walker.count);
    result[@"truncated"] = @(walker.truncated);
    return result;
}
