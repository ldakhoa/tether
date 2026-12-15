#import <UIKit/UIKit.h>

// An isolated simulator target. Each completed tap flips the whole view.
@interface Pulse : UIResponder <UIWindowSceneDelegate>
@property(nonatomic, strong) UIWindow *window;
@end

@implementation Pulse
- (void)scene:(UIScene *)scene willConnectToSession:(UISceneSession *)session options:(UISceneConnectionOptions *)options {
    self.window = [[UIWindow alloc] initWithWindowScene:(UIWindowScene *)scene];
    UIViewController *controller = [UIViewController new];
    UIButton *button = [UIButton buttonWithType:UIButtonTypeCustom];
    button.backgroundColor = UIColor.blueColor;
    button.accessibilityLabel = @"Fleet timing target";
    [button addTarget:self action:@selector(flip:) forControlEvents:UIControlEventTouchUpInside];
    controller.view = button;
    self.window.rootViewController = controller;
    [self.window makeKeyAndVisible];
}
- (void)flip:(UIButton *)button {
    button.selected = !button.selected;
    button.backgroundColor = button.selected ? UIColor.redColor : UIColor.blueColor;
}
@end

int main(int argc, char **argv) {
    @autoreleasepool {
        return UIApplicationMain(argc, argv, nil, nil);
    }
}
