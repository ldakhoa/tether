// Images: one layer drawn without its sublayers (what a 3D view stacks) or with them (a group),
// and the whole screen.

#import "TVPProbe.h"

#import <ImageIO/ImageIO.h>

/// The scale to draw `size` points at: the screen's, lowered so the longer side fits `maxPixels`.
static CGFloat TVPScale(CGSize size, CGFloat screenScale, NSInteger maxPixels) {
    CGFloat longest = MAX(size.width, size.height);
    CGFloat scale = screenScale > 0 ? screenScale : 1;
    if (longest * scale > maxPixels) scale = maxPixels / longest;
    return MAX(scale, 0.01);
}

static UIScreen *TVPScreenOfLayer(CALayer *layer) {
    for (CALayer *current = layer; current; current = current.superlayer) {
        if ([current.delegate isKindOfClass:UIWindow.class]) {
            UIWindowScene *scene = ((UIWindow *)current.delegate).windowScene;
            if (scene) return scene.screen;
        }
    }
    for (UIScene *scene in UIApplication.sharedApplication.connectedScenes) {
        if ([scene isKindOfClass:UIWindowScene.class]) return ((UIWindowScene *)scene).screen;
    }
    return nil;
}

/// The layers a group image of `root` must not draw: the sublayers of every secure text input
/// (a password field) at or inside `root`, which hold what was typed. A secure input's own layer
/// (its background and border) still draws. When `root` itself sits inside a secure input, all
/// of `root`'s sublayers. The walk does not go into a secure input's sublayers: hiding them hides
/// everything under them.
static NSArray<CALayer *> *TVPSecureTextSublayers(CALayer *root) {
    for (CALayer *ancestor = root.superlayer; ancestor; ancestor = ancestor.superlayer) {
        if (TVPIsSecureTextEntry(ancestor.delegate)) return [root.sublayers copy] ?: @[];
    }
    NSMutableArray<CALayer *> *hidden = [NSMutableArray array];
    NSMutableArray<CALayer *> *pending = [NSMutableArray arrayWithObject:root];
    while (pending.count > 0) {
        CALayer *layer = pending.lastObject;
        [pending removeLastObject];
        NSArray<CALayer *> *sublayers = layer.sublayers;
        if (sublayers.count == 0) continue;
        if (TVPIsSecureTextEntry(layer.delegate)) {
            [hidden addObjectsFromArray:sublayers];
        } else {
            [pending addObjectsFromArray:sublayers];
        }
    }
    return hidden;
}

UIImage *TVPRenderLayer(uint64_t identifier, NSInteger maxPixels, BOOL sublayers, NSError **error) {
    id object = TVPLookup(identifier);
    CALayer *layer = [object isKindOfClass:UIView.class] ? ((UIView *)object).layer : object;
    if (![layer isKindOfClass:CALayer.class]) {
        if (error) {
            *error = TVPMakeError(@"objectNotFound",
                [NSString stringWithFormat:@"There is no view or layer with id %llu any more.", identifier]);
        }
        return nil;
    }
    CGRect bounds = layer.bounds;
    if (!(bounds.size.width >= 0.5 && bounds.size.height >= 0.5) || !isfinite(bounds.size.width) || !isfinite(bounds.size.height)) {
        if (error) *error = TVPMakeError(@"nothingToDraw", @"The layer has no area to draw.");
        return nil;
    }
    UIGraphicsImageRendererFormat *format = [UIGraphicsImageRendererFormat preferredFormat];
    format.scale = TVPScale(bounds.size, TVPScreenOfLayer(layer).scale, maxPixels);
    format.opaque = NO;
    UIGraphicsImageRenderer *renderer = [[UIGraphicsImageRenderer alloc] initWithSize:bounds.size format:format];

    // Hide what must not be drawn for the moment of drawing (every sublayer for the layer alone;
    // what secure text inputs hold for a group), with implicit animations off, and put it back
    // before the transaction ends, so nothing changes on screen.
    NSArray<CALayer *> *hidden = sublayers ? TVPSecureTextSublayers(layer) : ([layer.sublayers copy] ?: @[]);
    NSMutableArray<NSNumber *> *wasHidden = [NSMutableArray arrayWithCapacity:hidden.count];
    [CATransaction begin];
    [CATransaction setDisableActions:YES];
    for (CALayer *sublayer in hidden) {
        [wasHidden addObject:@(sublayer.hidden)];
        sublayer.hidden = YES;
    }
    UIImage *image = nil;
    @try {
        image = [renderer imageWithActions:^(UIGraphicsImageRendererContext *context) {
            CGContextTranslateCTM(context.CGContext, -bounds.origin.x, -bounds.origin.y);
            [layer renderInContext:context.CGContext];
        }];
    } @finally {
        [hidden enumerateObjectsUsingBlock:^(CALayer *sublayer, NSUInteger index, BOOL *stop) {
            sublayer.hidden = wasHidden[index].boolValue;
        }];
        [CATransaction commit];
    }
    return image;
}

UIImage *TVPRenderScreen(NSInteger maxPixels, NSError **error) {
    UIApplication *application = UIApplication.sharedApplication;
    UIWindowScene *scene = nil;
    for (UIScene *candidate in application.connectedScenes) {
        if (![candidate isKindOfClass:UIWindowScene.class]) continue;
        if (!scene || candidate.activationState == UISceneActivationStateForegroundActive) scene = (UIWindowScene *)candidate;
        if (candidate.activationState == UISceneActivationStateForegroundActive) break;
    }
    if (!scene) {
        if (error) *error = TVPMakeError(@"nothingToDraw", @"The app has no window scene.");
        return nil;
    }
    CGRect screenBounds = scene.screen.bounds;
    NSMutableArray *indexed = [NSMutableArray array];
    [scene.windows enumerateObjectsUsingBlock:^(UIWindow *window, NSUInteger index, BOOL *stop) { [indexed addObject:@[window, @(index)]]; }];
    [indexed sortWithOptions:NSSortStable usingComparator:^NSComparisonResult(NSArray *a, NSArray *b) {
        UIWindowLevel left = ((UIWindow *)a[0]).windowLevel, right = ((UIWindow *)b[0]).windowLevel;
        return left < right ? NSOrderedAscending : left > right ? NSOrderedDescending : NSOrderedSame;
    }];
    BOOL active = application.applicationState == UIApplicationStateActive;
    UIGraphicsImageRendererFormat *format = [UIGraphicsImageRendererFormat preferredFormat];
    format.scale = TVPScale(screenBounds.size, scene.screen.scale, maxPixels);
    format.opaque = YES;
    UIGraphicsImageRenderer *renderer = [[UIGraphicsImageRenderer alloc] initWithSize:screenBounds.size format:format];
    return [renderer imageWithActions:^(UIGraphicsImageRendererContext *context) {
        [UIColor.blackColor setFill];
        UIRectFill(screenBounds);
        for (NSArray *pair in indexed) {
            UIWindow *window = pair[0];
            if (window.hidden || window.alpha <= 0.01) continue;
            CGContextSaveGState(context.CGContext);
            CGContextTranslateCTM(context.CGContext, window.frame.origin.x, window.frame.origin.y);
            // The full view hierarchy draw includes effects and system content, but works only while
            // the app is on screen; otherwise draw the layer tree.
            BOOL drawn = active && [window drawViewHierarchyInRect:window.bounds afterScreenUpdates:NO];
            if (!drawn) [window.layer renderInContext:context.CGContext];
            CGContextRestoreGState(context.CGContext);
        }
    }];
}

NSData *TVPPNGData(UIImage *image) {
    CGImageRef cgImage = image.CGImage;
    if (!cgImage) return nil;
    NSMutableData *data = [NSMutableData data];
    CGImageDestinationRef destination = CGImageDestinationCreateWithData((__bridge CFMutableDataRef)data, CFSTR("public.png"), 1, NULL);
    if (!destination) return nil;
    CGImageDestinationAddImage(destination, cgImage, NULL);
    BOOL finished = CGImageDestinationFinalize(destination);
    CFRelease(destination);
    return finished ? data : nil;
}
