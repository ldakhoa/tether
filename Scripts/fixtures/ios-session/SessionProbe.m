#import <UIKit/UIKit.h>
#import <Security/Security.h>
#import <AVFoundation/AVFoundation.h>

// Synthetic markers in this test application's sandbox and simulator
// keychain only. Do not read credentials or open the camera.
@interface SessionProbe : UIResponder <UIApplicationDelegate>
@property(nonatomic, strong) UIWindow *window;
@end

@implementation SessionProbe
- (BOOL)application:(UIApplication *)application didFinishLaunchingWithOptions:(NSDictionary *)options {
    NSURL *root = [NSFileManager.defaultManager URLsForDirectory:NSDocumentDirectory inDomains:NSUserDomainMask].firstObject;
    NSURL *file = [root URLByAppendingPathComponent:@"signed-in"];
    NSData *marker = [@"test-only" dataUsingEncoding:NSUTF8StringEncoding];
    NSMutableDictionary *query = [@{
        (__bridge id)kSecClass: (__bridge id)kSecClassGenericPassword,
        (__bridge id)kSecAttrService: @"dev.tether.sessionprobe",
        (__bridge id)kSecAttrAccount: @"synthetic"
    } mutableCopy];
    OSStatus key = SecItemCopyMatching((__bridge CFDictionaryRef)query, NULL);
    BOOL exists = [NSFileManager.defaultManager fileExistsAtPath:file.path];
    AVAuthorizationStatus camera = [AVCaptureDevice authorizationStatusForMediaType:AVMediaTypeVideo];
    NSArray *args = NSProcessInfo.processInfo.arguments;
    BOOL seed = [args containsObject:@"seed"];
    NSString *result = seed ? @"seed" : [args containsObject:@"reinstall"] ? @"reinstall" : @"resume";
    NSString *status = @"unexpected";
    if (seed && !exists && key == errSecItemNotFound && camera == AVAuthorizationStatusNotDetermined) {
        query[(__bridge id)kSecValueData] = marker;
        OSStatus added = SecItemAdd((__bridge CFDictionaryRef)query, NULL);
        if (added == errSecSuccess && [marker writeToURL:file atomically:YES]) status = @"seeded";
        else status = [NSString stringWithFormat:@"write %d", (int)added];
    } else if (!seed && exists && key == errSecSuccess && camera == AVAuthorizationStatusAuthorized &&
               [[NSData dataWithContentsOfURL:file] isEqualToData:marker]) {
        status = @"resumed";
    } else {
        status = [NSString stringWithFormat:@"state %d %d %ld", exists, (int)key, (long)camera];
    }
    [status writeToURL:[root URLByAppendingPathComponent:result] atomically:YES encoding:NSUTF8StringEncoding error:NULL];
    return YES;
}
@end

int main(int argc, char **argv) {
    @autoreleasepool {
        return UIApplicationMain(argc, argv, nil, NSStringFromClass(SessionProbe.class));
    }
}
