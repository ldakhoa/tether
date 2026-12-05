// A view's or layer's details on demand: the properties that matter for its class, grouped the
// way an inspector shows them, and its Auto Layout state with the constraints that affect it.
//
// Every value is typed (see PROTOCOL.md, "Property values"). Text of a secure text input, or of
// anything inside one, is never included.

#import "TVPProbe.h"

static const NSUInteger TVPDetailTextLimit = 2000;
static const NSUInteger TVPMaxConstraints = 500;

/// Collects one group's properties.
@interface TVPGroup : NSObject
@property (nonatomic, copy) NSString *title;
@property (nonatomic, strong) NSMutableArray *properties;
@end

@implementation TVPGroup

+ (instancetype)titled:(NSString *)title {
    TVPGroup *group = [TVPGroup new];
    group.title = title;
    group.properties = [NSMutableArray array];
    return group;
}

- (void)add:(NSString *)key title:(NSString *)title type:(NSString *)type value:(id)value {
    [self.properties addObject:@{@"key": key, @"title": title, @"type": type, @"value": value ?: NSNull.null}];
}
- (void)bool:(NSString *)key title:(NSString *)title value:(BOOL)value {
    [self add:key title:title type:@"bool" value:@(value)];
}
- (void)number:(NSString *)key title:(NSString *)title value:(double)value {
    [self add:key title:title type:@"number" value:TVPNumber(value)];
}
- (void)string:(NSString *)key title:(NSString *)title value:(NSString *)value {
    [self add:key title:title type:@"string" value:value];
}
- (void)color:(NSString *)key title:(NSString *)title value:(NSArray *)value {
    [self add:key title:title type:@"color" value:value];
}
- (void)rect:(NSString *)key title:(NSString *)title value:(CGRect)value {
    [self add:key title:title type:@"rect" value:TVPRectArray(value)];
}
- (void)size:(NSString *)key title:(NSString *)title value:(CGSize)value {
    [self add:key title:title type:@"size" value:TVPSizeArray(value)];
}
- (void)point:(NSString *)key title:(NSString *)title value:(CGPoint)value {
    [self add:key title:title type:@"point" value:TVPPointArray(value)];
}
- (void)insets:(NSString *)key title:(NSString *)title value:(UIEdgeInsets)value {
    [self add:key title:title type:@"insets" value:TVPInsetsArray(value)];
}
/// An enum, by name, with its raw value.
- (void)enumeration:(NSString *)key title:(NSString *)title name:(NSString *)name raw:(NSInteger)raw {
    [self.properties addObject:@{@"key": key, @"title": title, @"type": @"enum", @"value": name ?: @"unknown", @"raw": @(raw)}];
}
- (void)font:(NSString *)key title:(NSString *)title value:(UIFont *)font {
    if (!font) {
        [self add:key title:title type:@"font" value:nil];
        return;
    }
    [self add:key title:title type:@"font" value:@{@"name": font.fontName ?: @"", @"pointSize": TVPNumber(font.pointSize)}];
}
/// `{id, className, displayName?}` for an object another property points at.
static NSDictionary *TVPObjectReference(id object) {
    NSString *className = NSStringFromClass([object class]);
    NSMutableDictionary *reference = [@{@"id": @(TVPIdentify(object)), @"className": className} mutableCopy];
    NSString *readable = TVPReadableSwiftName(className);
    if (readable) reference[@"displayName"] = readable;
    return reference;
}
- (void)object:(NSString *)key title:(NSString *)title value:(id)object {
    [self add:key title:title type:@"object" value:object ? TVPObjectReference(object) : nil];
}
- (void)objects:(NSString *)key title:(NSString *)title value:(NSArray *)objects {
    NSMutableArray *references = [NSMutableArray array];
    for (id object in objects) [references addObject:TVPObjectReference(object)];
    [self add:key title:title type:@"objects" value:references];
}

- (NSDictionary *)dictionary {
    return @{@"title": self.title, @"properties": self.properties};
}

@end

// MARK: Enum names

static NSString *TVPName(NSInteger raw, NSArray<NSString *> *names) {
    return raw >= 0 && (NSUInteger)raw < names.count ? names[(NSUInteger)raw] : [NSString stringWithFormat:@"%ld", (long)raw];
}

static NSString *TVPContentModeName(UIViewContentMode mode) {
    return TVPName(mode, @[@"scaleToFill", @"scaleAspectFit", @"scaleAspectFill", @"redraw", @"center", @"top", @"bottom",
        @"left", @"right", @"topLeft", @"topRight", @"bottomLeft", @"bottomRight"]);
}

static NSString *TVPTextAlignmentName(NSTextAlignment alignment) {
    return TVPName(alignment, @[@"left", @"center", @"right", @"justified", @"natural"]);
}

static NSString *TVPLineBreakName(NSLineBreakMode mode) {
    return TVPName(mode, @[@"byWordWrapping", @"byCharWrapping", @"byClipping", @"byTruncatingHead", @"byTruncatingTail",
        @"byTruncatingMiddle"]);
}

static NSString *TVPAttributeName(NSLayoutAttribute attribute) {
    switch (attribute) {
        case NSLayoutAttributeLeft: return @"left";
        case NSLayoutAttributeRight: return @"right";
        case NSLayoutAttributeTop: return @"top";
        case NSLayoutAttributeBottom: return @"bottom";
        case NSLayoutAttributeLeading: return @"leading";
        case NSLayoutAttributeTrailing: return @"trailing";
        case NSLayoutAttributeWidth: return @"width";
        case NSLayoutAttributeHeight: return @"height";
        case NSLayoutAttributeCenterX: return @"centerX";
        case NSLayoutAttributeCenterY: return @"centerY";
        case NSLayoutAttributeLastBaseline: return @"lastBaseline";
        case NSLayoutAttributeFirstBaseline: return @"firstBaseline";
        case NSLayoutAttributeLeftMargin: return @"leftMargin";
        case NSLayoutAttributeRightMargin: return @"rightMargin";
        case NSLayoutAttributeTopMargin: return @"topMargin";
        case NSLayoutAttributeBottomMargin: return @"bottomMargin";
        case NSLayoutAttributeLeadingMargin: return @"leadingMargin";
        case NSLayoutAttributeTrailingMargin: return @"trailingMargin";
        case NSLayoutAttributeCenterXWithinMargins: return @"centerXWithinMargins";
        case NSLayoutAttributeCenterYWithinMargins: return @"centerYWithinMargins";
        case NSLayoutAttributeNotAnAttribute: return @"notAnAttribute";
    }
    return [NSString stringWithFormat:@"%ld", (long)attribute];
}

static NSString *TVPRelationName(NSLayoutRelation relation) {
    switch (relation) {
        case NSLayoutRelationLessThanOrEqual: return @"lessThanOrEqual";
        case NSLayoutRelationEqual: return @"equal";
        case NSLayoutRelationGreaterThanOrEqual: return @"greaterThanOrEqual";
    }
    return @"equal";
}

// MARK: Groups by class

static TVPGroup *TVPViewGroup(UIView *view) {
    TVPGroup *g = [TVPGroup titled:@"View"];
    [g rect:@"frame" title:@"Frame" value:view.frame];
    [g rect:@"bounds" title:@"Bounds" value:view.bounds];
    [g point:@"center" title:@"Center" value:view.center];
    if (!CGAffineTransformIsIdentity(view.transform)) {
        [g add:@"transform" title:@"Transform" type:@"transform" value:TVPTransformArray(view.layer.transform)];
    }
    [g number:@"alpha" title:@"Alpha" value:view.alpha];
    [g bool:@"hidden" title:@"Hidden" value:view.hidden];
    [g bool:@"opaque" title:@"Opaque" value:view.opaque];
    [g bool:@"clipsToBounds" title:@"Clips to Bounds" value:view.clipsToBounds];
    [g color:@"backgroundColor" title:@"Background" value:TVPUIColorArray(view.backgroundColor, view.traitCollection)];
    [g color:@"tintColor" title:@"Tint" value:TVPUIColorArray(view.tintColor, view.traitCollection)];
    [g enumeration:@"contentMode" title:@"Content Mode" name:TVPContentModeName(view.contentMode) raw:view.contentMode];
    [g bool:@"userInteractionEnabled" title:@"User Interaction Enabled" value:view.userInteractionEnabled];
    [g number:@"tag" title:@"Tag" value:view.tag];
    [g insets:@"layoutMargins" title:@"Layout Margins" value:view.layoutMargins];
    [g insets:@"safeAreaInsets" title:@"Safe Area Insets" value:view.safeAreaInsets];
    [g bool:@"preservesSuperviewLayoutMargins" title:@"Preserves Superview Margins" value:view.preservesSuperviewLayoutMargins];
    [g enumeration:@"semanticContentAttribute" title:@"Semantic Content" name:TVPName(view.semanticContentAttribute,
        @[@"unspecified", @"playback", @"spatial", @"forceLeftToRight", @"forceRightToLeft"]) raw:view.semanticContentAttribute];
    [g enumeration:@"userInterfaceStyle" title:@"Interface Style" name:TVPName(view.traitCollection.userInterfaceStyle,
        @[@"unspecified", @"light", @"dark"]) raw:view.traitCollection.userInterfaceStyle];
    if (view.superview) [g object:@"superview" title:@"Superview" value:view.superview];
    [g number:@"subviewCount" title:@"Subviews" value:view.subviews.count];
    return g;
}

static TVPGroup *TVPLayerGroup(CALayer *layer) {
    TVPGroup *g = [TVPGroup titled:@"Layer"];
    [g string:@"class" title:@"Class" value:NSStringFromClass(layer.class)];
    [g rect:@"frame" title:@"Frame" value:layer.frame];
    [g rect:@"bounds" title:@"Bounds" value:layer.bounds];
    [g point:@"position" title:@"Position" value:layer.position];
    [g point:@"anchorPoint" title:@"Anchor Point" value:layer.anchorPoint];
    [g number:@"zPosition" title:@"Z Position" value:layer.zPosition];
    if (!CATransform3DIsIdentity(layer.transform)) {
        [g add:@"transform" title:@"Transform" type:@"transform" value:TVPTransformArray(layer.transform)];
    }
    [g number:@"opacity" title:@"Opacity" value:layer.opacity];
    [g bool:@"hidden" title:@"Hidden" value:layer.hidden];
    [g bool:@"opaque" title:@"Opaque" value:layer.opaque];
    [g color:@"backgroundColor" title:@"Background" value:TVPColorArray(layer.backgroundColor)];
    [g number:@"cornerRadius" title:@"Corner Radius" value:layer.cornerRadius];
    [g string:@"cornerCurve" title:@"Corner Curve" value:layer.cornerCurve];
    [g number:@"maskedCorners" title:@"Masked Corners" value:layer.maskedCorners];
    [g bool:@"masksToBounds" title:@"Masks to Bounds" value:layer.masksToBounds];
    [g number:@"borderWidth" title:@"Border Width" value:layer.borderWidth];
    [g color:@"borderColor" title:@"Border Color" value:TVPColorArray(layer.borderColor)];
    [g color:@"shadowColor" title:@"Shadow Color" value:TVPColorArray(layer.shadowColor)];
    [g number:@"shadowOpacity" title:@"Shadow Opacity" value:layer.shadowOpacity];
    [g size:@"shadowOffset" title:@"Shadow Offset" value:layer.shadowOffset];
    [g number:@"shadowRadius" title:@"Shadow Radius" value:layer.shadowRadius];
    [g bool:@"hasShadowPath" title:@"Shadow Path" value:layer.shadowPath != NULL];
    [g bool:@"hasContents" title:@"Has Contents" value:layer.contents != nil];
    [g string:@"contentsGravity" title:@"Contents Gravity" value:layer.contentsGravity];
    [g number:@"contentsScale" title:@"Contents Scale" value:layer.contentsScale];
    [g bool:@"hasMask" title:@"Mask" value:layer.mask != nil];
    [g bool:@"shouldRasterize" title:@"Rasterizes" value:layer.shouldRasterize];
    [g number:@"sublayerCount" title:@"Sublayers" value:layer.sublayers.count];
    if ([layer isKindOfClass:CAShapeLayer.class]) {
        CAShapeLayer *shape = (CAShapeLayer *)layer;
        [g color:@"fillColor" title:@"Fill Color" value:TVPColorArray(shape.fillColor)];
        [g color:@"strokeColor" title:@"Stroke Color" value:TVPColorArray(shape.strokeColor)];
        [g number:@"lineWidth" title:@"Line Width" value:shape.lineWidth];
    }
    if ([layer isKindOfClass:CAGradientLayer.class]) {
        CAGradientLayer *gradient = (CAGradientLayer *)layer;
        [g string:@"gradientType" title:@"Gradient Type" value:gradient.type];
        [g point:@"startPoint" title:@"Start Point" value:gradient.startPoint];
        [g point:@"endPoint" title:@"End Point" value:gradient.endPoint];
        [g number:@"colorCount" title:@"Colors" value:gradient.colors.count];
    }
    return g;
}

static TVPGroup *TVPLabelGroup(UILabel *label) {
    TVPGroup *g = [TVPGroup titled:@"Label"];
    [g string:@"text" title:@"Text" value:TVPTruncated(label.text ?: label.attributedText.string, TVPDetailTextLimit)];
    [g bool:@"attributed" title:@"Attributed" value:label.attributedText.length > 0 && label.attributedText.length != label.text.length];
    [g font:@"font" title:@"Font" value:label.font];
    [g color:@"textColor" title:@"Color" value:TVPUIColorArray(label.textColor, label.traitCollection)];
    [g enumeration:@"textAlignment" title:@"Alignment" name:TVPTextAlignmentName(label.textAlignment) raw:label.textAlignment];
    [g number:@"numberOfLines" title:@"Lines" value:label.numberOfLines];
    [g enumeration:@"lineBreakMode" title:@"Line Break" name:TVPLineBreakName(label.lineBreakMode) raw:label.lineBreakMode];
    [g bool:@"adjustsFontSizeToFitWidth" title:@"Shrinks to Fit" value:label.adjustsFontSizeToFitWidth];
    [g number:@"minimumScaleFactor" title:@"Minimum Scale" value:label.minimumScaleFactor];
    [g bool:@"adjustsFontForContentSizeCategory" title:@"Dynamic Type" value:label.adjustsFontForContentSizeCategory];
    [g number:@"preferredMaxLayoutWidth" title:@"Preferred Max Width" value:label.preferredMaxLayoutWidth];
    [g bool:@"enabled" title:@"Enabled" value:label.enabled];
    [g bool:@"highlighted" title:@"Highlighted" value:label.highlighted];
    return g;
}

static TVPGroup *TVPControlGroup(UIControl *control) {
    TVPGroup *g = [TVPGroup titled:@"Control"];
    [g bool:@"enabled" title:@"Enabled" value:control.enabled];
    [g bool:@"selected" title:@"Selected" value:control.selected];
    [g bool:@"highlighted" title:@"Highlighted" value:control.highlighted];
    [g enumeration:@"contentHorizontalAlignment" title:@"Horizontal Alignment" name:TVPName(control.contentHorizontalAlignment,
        @[@"center", @"left", @"right", @"fill", @"leading", @"trailing"]) raw:control.contentHorizontalAlignment];
    [g enumeration:@"contentVerticalAlignment" title:@"Vertical Alignment" name:TVPName(control.contentVerticalAlignment,
        @[@"center", @"top", @"bottom", @"fill"]) raw:control.contentVerticalAlignment];
    [g number:@"targetCount" title:@"Targets" value:control.allTargets.count];
    return g;
}

static TVPGroup *TVPButtonGroup(UIButton *button) {
    TVPGroup *g = [TVPGroup titled:@"Button"];
    [g enumeration:@"buttonType" title:@"Type" name:TVPName(button.buttonType,
        @[@"custom", @"system", @"detailDisclosure", @"infoLight", @"infoDark", @"contactAdd", @"plain", @"close"]) raw:button.buttonType];
    [g string:@"currentTitle" title:@"Title" value:TVPTruncated(button.currentTitle ?: button.currentAttributedTitle.string, TVPDetailTextLimit)];
    [g color:@"currentTitleColor" title:@"Title Color" value:TVPUIColorArray(button.currentTitleColor, button.traitCollection)];
    UIImage *image = button.currentImage;
    [g add:@"currentImageSize" title:@"Image Size" type:@"size" value:image ? TVPSizeArray(image.size) : nil];
    UIButtonConfiguration *configuration = button.configuration;
    [g bool:@"hasConfiguration" title:@"Configuration" value:configuration != nil];
    if (configuration) {
        [g string:@"configurationTitle" title:@"Configuration Title" value:TVPTruncated(configuration.title, TVPDetailTextLimit)];
        [g string:@"configurationSubtitle" title:@"Configuration Subtitle" value:TVPTruncated(configuration.subtitle, TVPDetailTextLimit)];
        [g color:@"baseBackgroundColor" title:@"Base Background" value:TVPUIColorArray(configuration.baseBackgroundColor, button.traitCollection)];
        [g color:@"baseForegroundColor" title:@"Base Foreground" value:TVPUIColorArray(configuration.baseForegroundColor, button.traitCollection)];
    }
    [g enumeration:@"role" title:@"Role" name:TVPName(button.role, @[@"normal", @"primary", @"cancel", @"destructive"]) raw:button.role];
    [g bool:@"hasMenu" title:@"Menu" value:button.menu != nil];
    [g bool:@"showsMenuAsPrimaryAction" title:@"Menu as Primary Action" value:button.showsMenuAsPrimaryAction];
    return g;
}

static TVPGroup *TVPImageViewGroup(UIImageView *imageView) {
    TVPGroup *g = [TVPGroup titled:@"Image View"];
    UIImage *image = imageView.image;
    [g bool:@"hasImage" title:@"Image" value:image != nil];
    if (image) {
        [g size:@"imageSize" title:@"Image Size" value:image.size];
        [g number:@"imageScale" title:@"Image Scale" value:image.scale];
        [g bool:@"symbolImage" title:@"Symbol" value:image.isSymbolImage];
        [g enumeration:@"renderingMode" title:@"Rendering" name:TVPName(image.renderingMode,
            @[@"automatic", @"alwaysOriginal", @"alwaysTemplate"]) raw:image.renderingMode];
    }
    [g bool:@"highlighted" title:@"Highlighted" value:imageView.highlighted];
    [g bool:@"animating" title:@"Animating" value:imageView.isAnimating];
    return g;
}

static TVPGroup *TVPScrollViewGroup(UIScrollView *scrollView) {
    TVPGroup *g = [TVPGroup titled:@"Scroll View"];
    [g point:@"contentOffset" title:@"Content Offset" value:scrollView.contentOffset];
    [g size:@"contentSize" title:@"Content Size" value:scrollView.contentSize];
    [g insets:@"contentInset" title:@"Content Inset" value:scrollView.contentInset];
    [g insets:@"adjustedContentInset" title:@"Adjusted Inset" value:scrollView.adjustedContentInset];
    [g enumeration:@"contentInsetAdjustmentBehavior" title:@"Inset Adjustment" name:TVPName(scrollView.contentInsetAdjustmentBehavior,
        @[@"automatic", @"scrollableAxes", @"never", @"always"]) raw:scrollView.contentInsetAdjustmentBehavior];
    [g bool:@"scrollEnabled" title:@"Scrolling Enabled" value:scrollView.scrollEnabled];
    [g bool:@"pagingEnabled" title:@"Paging" value:scrollView.pagingEnabled];
    [g bool:@"bounces" title:@"Bounces" value:scrollView.bounces];
    [g bool:@"alwaysBounceVertical" title:@"Always Bounce Vertically" value:scrollView.alwaysBounceVertical];
    [g bool:@"alwaysBounceHorizontal" title:@"Always Bounce Horizontally" value:scrollView.alwaysBounceHorizontal];
    [g bool:@"showsVerticalScrollIndicator" title:@"Vertical Indicator" value:scrollView.showsVerticalScrollIndicator];
    [g bool:@"showsHorizontalScrollIndicator" title:@"Horizontal Indicator" value:scrollView.showsHorizontalScrollIndicator];
    [g number:@"zoomScale" title:@"Zoom" value:scrollView.zoomScale];
    [g number:@"minimumZoomScale" title:@"Minimum Zoom" value:scrollView.minimumZoomScale];
    [g number:@"maximumZoomScale" title:@"Maximum Zoom" value:scrollView.maximumZoomScale];
    [g enumeration:@"keyboardDismissMode" title:@"Keyboard Dismiss" name:TVPName(scrollView.keyboardDismissMode,
        @[@"none", @"onDrag", @"interactive", @"onDragWithAccessory", @"interactiveWithAccessory"]) raw:scrollView.keyboardDismissMode];
    [g bool:@"dragging" title:@"Dragging" value:scrollView.dragging];
    [g bool:@"decelerating" title:@"Decelerating" value:scrollView.decelerating];
    [g bool:@"hasRefreshControl" title:@"Refresh Control" value:scrollView.refreshControl != nil];
    return g;
}

static TVPGroup *TVPStackViewGroup(UIStackView *stack) {
    TVPGroup *g = [TVPGroup titled:@"Stack View"];
    [g enumeration:@"axis" title:@"Axis" name:stack.axis == UILayoutConstraintAxisVertical ? @"vertical" : @"horizontal" raw:stack.axis];
    [g enumeration:@"distribution" title:@"Distribution" name:TVPName(stack.distribution,
        @[@"fill", @"fillEqually", @"fillProportionally", @"equalSpacing", @"equalCentering"]) raw:stack.distribution];
    [g enumeration:@"alignment" title:@"Alignment" name:TVPName(stack.alignment,
        @[@"fill", @"leading", @"firstBaseline", @"center", @"trailing", @"lastBaseline"]) raw:stack.alignment];
    [g number:@"spacing" title:@"Spacing" value:stack.spacing];
    [g bool:@"baselineRelativeArrangement" title:@"Baseline Relative" value:stack.baselineRelativeArrangement];
    [g bool:@"layoutMarginsRelativeArrangement" title:@"Margins Relative" value:stack.layoutMarginsRelativeArrangement];
    [g objects:@"arrangedSubviews" title:@"Arranged Subviews" value:stack.arrangedSubviews];
    return g;
}

static void TVPAddTextInputTraits(TVPGroup *g, id<UITextInputTraits> input) {
    [g bool:@"secureTextEntry" title:@"Secure Entry" value:TVPIsSecureTextEntry(input)];
    if ([input respondsToSelector:@selector(keyboardType)]) {
        [g enumeration:@"keyboardType" title:@"Keyboard" name:TVPName(input.keyboardType, @[@"default", @"asciiCapable",
            @"numbersAndPunctuation", @"URL", @"numberPad", @"phonePad", @"namePhonePad", @"emailAddress", @"decimalPad",
            @"twitter", @"webSearch", @"asciiCapableNumberPad"]) raw:input.keyboardType];
    }
    if ([input respondsToSelector:@selector(returnKeyType)]) {
        [g enumeration:@"returnKeyType" title:@"Return Key" name:TVPName(input.returnKeyType, @[@"default", @"go", @"google",
            @"join", @"next", @"route", @"search", @"send", @"yahoo", @"done", @"emergencyCall", @"continue"]) raw:input.returnKeyType];
    }
    if ([input respondsToSelector:@selector(autocapitalizationType)]) {
        [g enumeration:@"autocapitalizationType" title:@"Capitalization" name:TVPName(input.autocapitalizationType,
            @[@"none", @"words", @"sentences", @"allCharacters"]) raw:input.autocapitalizationType];
    }
    if ([input respondsToSelector:@selector(textContentType)]) [g string:@"textContentType" title:@"Content Type" value:input.textContentType];
}

static TVPGroup *TVPTextFieldGroup(UITextField *field, BOOL secure) {
    TVPGroup *g = [TVPGroup titled:@"Text Field"];
    // Never the text of a secure field, nor its length.
    if (!secure) [g string:@"text" title:@"Text" value:TVPTruncated(field.text, TVPDetailTextLimit)];
    [g string:@"placeholder" title:@"Placeholder" value:TVPTruncated(field.placeholder ?: field.attributedPlaceholder.string, TVPDetailTextLimit)];
    [g font:@"font" title:@"Font" value:field.font];
    [g color:@"textColor" title:@"Color" value:TVPUIColorArray(field.textColor, field.traitCollection)];
    [g enumeration:@"textAlignment" title:@"Alignment" name:TVPTextAlignmentName(field.textAlignment) raw:field.textAlignment];
    [g enumeration:@"borderStyle" title:@"Border" name:TVPName(field.borderStyle, @[@"none", @"line", @"bezel", @"roundedRect"]) raw:field.borderStyle];
    [g enumeration:@"clearButtonMode" title:@"Clear Button" name:TVPName(field.clearButtonMode,
        @[@"never", @"whileEditing", @"unlessEditing", @"always"]) raw:field.clearButtonMode];
    [g bool:@"editing" title:@"Editing" value:field.editing];
    TVPAddTextInputTraits(g, field);
    return g;
}

static TVPGroup *TVPTextViewGroup(UITextView *textView, BOOL secure) {
    TVPGroup *g = [TVPGroup titled:@"Text View"];
    if (!secure) [g string:@"text" title:@"Text" value:TVPTruncated(textView.text, TVPDetailTextLimit)];
    [g font:@"font" title:@"Font" value:textView.font];
    [g color:@"textColor" title:@"Color" value:TVPUIColorArray(textView.textColor, textView.traitCollection)];
    [g enumeration:@"textAlignment" title:@"Alignment" name:TVPTextAlignmentName(textView.textAlignment) raw:textView.textAlignment];
    [g bool:@"editable" title:@"Editable" value:textView.editable];
    [g bool:@"selectable" title:@"Selectable" value:textView.selectable];
    [g insets:@"textContainerInset" title:@"Container Inset" value:textView.textContainerInset];
    TVPAddTextInputTraits(g, textView);
    return g;
}

static TVPGroup *TVPAccessibilityGroup(UIView *view, BOOL secure) {
    TVPGroup *g = [TVPGroup titled:@"Accessibility"];
    [g bool:@"isAccessibilityElement" title:@"Element" value:view.isAccessibilityElement];
    [g string:@"accessibilityIdentifier" title:@"Identifier" value:TVPTruncated(view.accessibilityIdentifier, TVPDetailTextLimit)];
    if (!secure) {
        [g string:@"accessibilityLabel" title:@"Label" value:TVPTruncated(view.accessibilityLabel, TVPDetailTextLimit)];
        [g string:@"accessibilityHint" title:@"Hint" value:TVPTruncated(view.accessibilityHint, TVPDetailTextLimit)];
    }
    [g number:@"accessibilityTraits" title:@"Traits" value:view.accessibilityTraits];
    [g bool:@"accessibilityElementsHidden" title:@"Elements Hidden" value:view.accessibilityElementsHidden];
    return g;
}

// MARK: Auto Layout

static id TVPLayoutItem(id item) {
    if (!item) return NSNull.null;
    NSMutableDictionary *result = [NSMutableDictionary dictionary];
    result[@"id"] = @(TVPIdentify(item));
    result[@"className"] = NSStringFromClass([item class]);
    NSString *readable = TVPReadableSwiftName(NSStringFromClass([item class]));
    if (readable) result[@"displayName"] = readable;
    if ([item isKindOfClass:UIView.class]) {
        result[@"kind"] = @"view";
        NSString *identifier = ((UIView *)item).accessibilityIdentifier;
        if (identifier.length) result[@"accessibilityIdentifier"] = TVPTruncated(identifier, 200);
    } else if ([item isKindOfClass:UILayoutGuide.class]) {
        UILayoutGuide *guide = item;
        result[@"kind"] = @"layoutGuide";
        if (guide.identifier.length) result[@"identifier"] = guide.identifier;
        UIView *owner = guide.owningView;
        if (owner) {
            result[@"owningViewID"] = @(TVPIdentify(owner));
            NSString *ownerName = NSStringFromClass(owner.class);
            result[@"owningViewClassName"] = TVPReadableSwiftName(ownerName) ?: ownerName;
        }
    } else {
        result[@"kind"] = @"other";
    }
    return result;
}

static NSDictionary *TVPConstraint(NSLayoutConstraint *constraint, NSArray *axes, BOOL affectsLayout) {
    NSMutableDictionary *result = [NSMutableDictionary dictionary];
    result[@"id"] = @(TVPIdentify(constraint));
    result[@"className"] = NSStringFromClass(constraint.class);
    result[@"firstItem"] = TVPLayoutItem(constraint.firstItem);
    result[@"firstAttribute"] = TVPAttributeName(constraint.firstAttribute);
    result[@"relation"] = TVPRelationName(constraint.relation);
    result[@"secondItem"] = TVPLayoutItem(constraint.secondItem);
    result[@"secondAttribute"] = TVPAttributeName(constraint.secondAttribute);
    result[@"multiplier"] = TVPNumber(constraint.multiplier);
    result[@"constant"] = TVPNumber(constraint.constant);
    result[@"priority"] = TVPNumber(constraint.priority);
    result[@"active"] = @(constraint.active);
    if (constraint.identifier.length) result[@"identifier"] = constraint.identifier;
    result[@"axes"] = axes;
    result[@"affectsLayout"] = @(affectsLayout);
    return result;
}

static NSDictionary *TVPAxisPriorities(UIView *view, BOOL hugging) {
    UILayoutPriority horizontal = hugging ? [view contentHuggingPriorityForAxis:UILayoutConstraintAxisHorizontal]
                                          : [view contentCompressionResistancePriorityForAxis:UILayoutConstraintAxisHorizontal];
    UILayoutPriority vertical = hugging ? [view contentHuggingPriorityForAxis:UILayoutConstraintAxisVertical]
                                        : [view contentCompressionResistancePriorityForAxis:UILayoutConstraintAxisVertical];
    return @{@"horizontal": TVPNumber(horizontal), @"vertical": TVPNumber(vertical)};
}

static NSString *TVPAxisOfAttribute(NSLayoutAttribute attribute) {
    switch (attribute) {
        case NSLayoutAttributeLeft: case NSLayoutAttributeRight: case NSLayoutAttributeLeading:
        case NSLayoutAttributeTrailing: case NSLayoutAttributeWidth: case NSLayoutAttributeCenterX:
        case NSLayoutAttributeLeftMargin: case NSLayoutAttributeRightMargin: case NSLayoutAttributeLeadingMargin:
        case NSLayoutAttributeTrailingMargin: case NSLayoutAttributeCenterXWithinMargins:
            return @"horizontal";
        case NSLayoutAttributeNotAnAttribute:
            return nil;
        default:
            return @"vertical";
    }
}

/// Whether `item` is `view` or one of its layout guides.
static BOOL TVPIsItemOfView(id item, UIView *view) {
    if (item == view) return YES;
    return [item isKindOfClass:UILayoutGuide.class] && ((UILayoutGuide *)item).owningView == view;
}

static NSDictionary *TVPLayout(UIView *view) {
    NSMutableDictionary *layout = [NSMutableDictionary dictionary];
    layout[@"translatesAutoresizingMaskIntoConstraints"] = @(view.translatesAutoresizingMaskIntoConstraints);
    layout[@"autoresizingMask"] = @(view.autoresizingMask);
    layout[@"hasAmbiguousLayout"] = @(view.hasAmbiguousLayout);
    CGSize intrinsic = view.intrinsicContentSize;
    // UIViewNoIntrinsicMetric (-1) means "none" for that dimension.
    layout[@"intrinsicContentSize"] = @[
        intrinsic.width == UIViewNoIntrinsicMetric ? NSNull.null : TVPNumber(intrinsic.width),
        intrinsic.height == UIViewNoIntrinsicMetric ? NSNull.null : TVPNumber(intrinsic.height),
    ];
    layout[@"contentHugging"] = TVPAxisPriorities(view, YES);
    layout[@"compressionResistance"] = TVPAxisPriorities(view, NO);
    layout[@"alignmentRectInsets"] = TVPInsetsArray(view.alignmentRectInsets);

    // The constraints affecting each axis, merged, each marked with the axes it affects.
    // (constraintsAffectingLayoutForAxis: is meant for debugging; it is public API.)
    NSMapTable<NSLayoutConstraint *, NSMutableArray *> *axes = [NSMapTable strongToStrongObjectsMapTable];
    NSMutableArray<NSLayoutConstraint *> *ordered = [NSMutableArray array];
    for (NSNumber *axis in @[@(UILayoutConstraintAxisHorizontal), @(UILayoutConstraintAxisVertical)]) {
        NSString *axisName = axis.integerValue == UILayoutConstraintAxisHorizontal ? @"horizontal" : @"vertical";
        for (NSLayoutConstraint *constraint in [view constraintsAffectingLayoutForAxis:axis.integerValue]) {
            NSMutableArray *list = [axes objectForKey:constraint];
            if (!list) {
                if (ordered.count >= TVPMaxConstraints) break;
                list = [NSMutableArray array];
                [axes setObject:list forKey:constraint];
                [ordered addObject:constraint];
            }
            [list addObject:axisName];
        }
    }
    NSUInteger affecting = ordered.count;
    // constraintsAffectingLayoutForAxis: names only what determines the current frame, so it
    // leaves out, say, a satisfied inequality or a lower-priority constraint. Add every active
    // constraint installed on the view or an ancestor that mentions the view or its guides.
    NSUInteger ancestors = 0;
    for (UIView *holder = view; holder && ancestors < 64 && ordered.count < TVPMaxConstraints; holder = holder.superview, ancestors++) {
        for (NSLayoutConstraint *constraint in holder.constraints) {
            if (ordered.count >= TVPMaxConstraints) break;
            if (!constraint.active || [axes objectForKey:constraint]) continue;
            if (!TVPIsItemOfView(constraint.firstItem, view) && !TVPIsItemOfView(constraint.secondItem, view)) continue;
            NSString *axis = TVPAxisOfAttribute(constraint.firstAttribute) ?: TVPAxisOfAttribute(constraint.secondAttribute);
            [axes setObject:(axis ? [NSMutableArray arrayWithObject:axis] : [NSMutableArray array]) forKey:constraint];
            [ordered addObject:constraint];
        }
    }
    NSMutableArray *constraints = [NSMutableArray array];
    [ordered enumerateObjectsUsingBlock:^(NSLayoutConstraint *constraint, NSUInteger index, BOOL *stop) {
        [constraints addObject:TVPConstraint(constraint, [axes objectForKey:constraint], index < affecting)];
    }];
    layout[@"constraints"] = constraints;
    return layout;
}

// MARK: Details

NSDictionary *TVPDetails(uint64_t identifier, NSError **error) {
    id object = TVPLookup(identifier);
    if (!object || !([object isKindOfClass:UIView.class] || [object isKindOfClass:CALayer.class])) {
        if (error) {
            *error = TVPMakeError(@"objectNotFound",
                [NSString stringWithFormat:@"There is no view or layer with id %llu any more.", identifier]);
        }
        return nil;
    }
    NSMutableDictionary *result = [NSMutableDictionary dictionary];
    result[@"id"] = @(identifier);
    result[@"className"] = NSStringFromClass([object class]);
    result[@"classChain"] = TVPClassChain([object class]);
    NSString *readable = TVPReadableSwiftName(NSStringFromClass([object class]));
    if (readable) result[@"displayName"] = readable;
    NSMutableArray *groups = [NSMutableArray array];
    if ([object isKindOfClass:UIView.class]) {
        UIView *view = object;
        BOOL secure = TVPIsInsideSecureTextEntry(view);
        result[@"kind"] = @"view";
        result[@"layerID"] = @(TVPIdentify(view.layer));
        if (view.superview) result[@"superviewID"] = @(TVPIdentify(view.superview));
        if ([view isKindOfClass:UILabel.class] && !secure) [groups addObject:TVPLabelGroup((UILabel *)view).dictionary];
        if ([view isKindOfClass:UIButton.class] && !secure) [groups addObject:TVPButtonGroup((UIButton *)view).dictionary];
        if ([view isKindOfClass:UITextField.class]) [groups addObject:TVPTextFieldGroup((UITextField *)view, secure).dictionary];
        if ([view isKindOfClass:UITextView.class]) [groups addObject:TVPTextViewGroup((UITextView *)view, secure).dictionary];
        if ([view isKindOfClass:UIControl.class]) [groups addObject:TVPControlGroup((UIControl *)view).dictionary];
        if ([view isKindOfClass:UIImageView.class]) [groups addObject:TVPImageViewGroup((UIImageView *)view).dictionary];
        if ([view isKindOfClass:UIStackView.class]) [groups addObject:TVPStackViewGroup((UIStackView *)view).dictionary];
        if ([view isKindOfClass:UIScrollView.class]) [groups addObject:TVPScrollViewGroup((UIScrollView *)view).dictionary];
        [groups addObject:TVPViewGroup(view).dictionary];
        [groups addObject:TVPLayerGroup(view.layer).dictionary];
        [groups addObject:TVPAccessibilityGroup(view, secure).dictionary];
        result[@"layout"] = TVPLayout(view);
    } else {
        CALayer *layer = object;
        result[@"kind"] = @"layer";
        result[@"layerID"] = @(identifier);
        if (layer.superlayer) result[@"superlayerID"] = @(TVPIdentify(layer.superlayer));
        if ([layer isKindOfClass:CATextLayer.class]) {
            TVPGroup *text = [TVPGroup titled:@"Text Layer"];
            id string = ((CATextLayer *)layer).string;
            NSString *plain = [string isKindOfClass:NSAttributedString.class] ? [string string] : string;
            BOOL secure = NO;
            for (CALayer *current = layer; current && !secure; current = current.superlayer) {
                secure = [current.delegate isKindOfClass:UIView.class] && TVPIsInsideSecureTextEntry((UIView *)current.delegate);
            }
            if (!secure) [text string:@"string" title:@"String" value:TVPTruncated([plain isKindOfClass:NSString.class] ? plain : nil, TVPDetailTextLimit)];
            [text number:@"fontSize" title:@"Font Size" value:((CATextLayer *)layer).fontSize];
            [groups addObject:text.dictionary];
        }
        [groups addObject:TVPLayerGroup(layer).dictionary];
    }
    result[@"groups"] = groups;
    return result;
}
