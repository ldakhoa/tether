#import <UIKit/UIKit.h>

// An isolated simulator target. Each completed tap flips the whole view.
@interface Pulse : UIResponder <UIWindowSceneDelegate>
@property(nonatomic, strong) UIWindow *window;
@property(nonatomic, strong) UILabel *status;
@property(nonatomic, strong) UILabel *value;
@end

@implementation Pulse
- (void)scene:(UIScene *)scene willConnectToSession:(UISceneSession *)session options:(UISceneConnectionOptions *)options {
    self.window = [[UIWindow alloc] initWithWindowScene:(UIWindowScene *)scene];
    UIViewController *controller = [UIViewController new];
    UIButton *button = [UIButton buttonWithType:UIButtonTypeCustom];
    button.backgroundColor = UIColor.blueColor;
    button.accessibilityLabel = @"Fleet timing target";
    [button addTarget:self action:@selector(flip:event:) forControlEvents:UIControlEventTouchUpInside];
    UIView *surface = [UIView new];
    controller.view = surface;
    button.frame = surface.bounds;
    button.autoresizingMask = UIViewAutoresizingFlexibleWidth | UIViewAutoresizingFlexibleHeight;
    [surface addSubview:button];
    self.window.rootViewController = controller;
    [self.window makeKeyAndVisible];
    if ([NSProcessInfo.processInfo.arguments containsObject:@"--check-keyboard"]) {
        UITextField *field = [[UITextField alloc] initWithFrame:CGRectMake(20, 75, 260, 46)];
        field.accessibilityLabel = @"Pulse input";
        field.backgroundColor = UIColor.whiteColor;
        field.textColor = UIColor.blackColor;
        field.autocorrectionType = UITextAutocorrectionTypeNo;
        field.autocapitalizationType = UITextAutocapitalizationTypeNone;
        field.returnKeyType = UIReturnKeyDone;
        [field addTarget:self action:@selector(edited:) forControlEvents:
            UIControlEventEditingDidBegin | UIControlEventEditingChanged | UIControlEventEditingDidEnd];
        [surface addSubview:field];
        self.value = [[UILabel alloc] initWithFrame:CGRectMake(20, 164, 275, 32)];
        self.value.textColor = UIColor.whiteColor;
        self.value.text = @"Pulse value []";
        [surface addSubview:self.value];
        self.status = [[UILabel alloc] initWithFrame:CGRectMake(20, 127, 275, 32)];
        self.status.textColor = UIColor.whiteColor;
        self.status.text = @"Pulse keyboard hidden";
        [surface addSubview:self.status];
        for (NSString *name in @[UIKeyboardDidShowNotification, UIKeyboardDidHideNotification,
                                  UIKeyboardDidChangeFrameNotification]) {
            [NSNotificationCenter.defaultCenter addObserver:self selector:@selector(keyboard:) name:name object:nil];
        }
    }
}
- (void)edited:(UITextField *)field {
    self.value.text = [NSString stringWithFormat:@"Pulse value [%@]%@", field.text,
                       field.isFirstResponder ? @" focused" : @""];
}
- (void)keyboard:(NSNotification *)notification {
    CGRect frame = [notification.userInfo[UIKeyboardFrameEndUserInfoKey] CGRectValue];
    CGRect overlap = CGRectIntersection(self.window.bounds, frame);
    // A hardware keyboard alone can still display a short assistant bar.
    BOOL visible = ![notification.name isEqualToString:UIKeyboardDidHideNotification] && CGRectGetHeight(overlap) > 100;
    self.status.text = visible ? @"Pulse keyboard visible" : @"Pulse keyboard hidden";
}
- (void)flip:(UIButton *)button event:(UIEvent *)event {
    if (self.status) {
        UITouch *touch = [event touchesForView:button].anyObject;
        CGPoint point = [touch locationInView:self.window];
        if (!touch || fabs(point.x - 120) > 12 || fabs(point.y - 240) > 12) return;
    }
    button.selected = !button.selected;
    button.backgroundColor = button.selected ? UIColor.redColor : UIColor.blueColor;
}
@end

int main(int argc, char **argv) {
    @autoreleasepool {
        return UIApplicationMain(argc, argv, nil, nil);
    }
}
