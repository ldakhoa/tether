#import <UIKit/UIKit.h>
#import <Security/Security.h>
#import <AVFoundation/AVFoundation.h>

// Synthetic markers only. Never read pasteboard contents, credentials or camera images.
// The driver requests this check only on a dedicated simulator with Mac sync off.
static BOOL checkPrivatePasteboard(BOOL seed, NSData *marker) {
    UIPasteboard *board = UIPasteboard.generalPasteboard;
    NSString *type = @"dev.tether.sessionprobe.lease";
    if (seed) {
        if (board.numberOfItems != 0) return NO;
        [board setItems:@[@{type: marker}] options:@{UIPasteboardOptionLocalOnly: @YES}];
    }
    return board.numberOfItems == 1 && [board containsPasteboardTypes:@[type]];
}

@interface SessionProbe : UIResponder <UIApplicationDelegate>
@property(nonatomic, strong) UIWindow *window;
@property(nonatomic, copy) void (^pendingCheck)(void);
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
    NSURL *report = [root URLByAppendingPathComponent:result];
    if ([args containsObject:@"private-pasteboard"] &&
        [status isEqualToString:(seed ? @"seeded" : @"resumed")]) {
        // UIPasteboard access requires a foreground app. Publish the receipt
        // only after the check, once even if the app becomes active again.
        self.pendingCheck = ^{
            NSString *receipt = checkPrivatePasteboard(seed, marker)
                ? [status stringByAppendingString:@"-private"] : @"pasteboard";
            [receipt writeToURL:report atomically:YES encoding:NSUTF8StringEncoding error:NULL];
        };
    } else {
        [status writeToURL:report atomically:YES encoding:NSUTF8StringEncoding error:NULL];
    }
    return YES;
}

- (void)applicationDidBecomeActive:(UIApplication *)application {
    void (^check)(void) = self.pendingCheck;
    self.pendingCheck = nil;
    if (check) check();
}
@end

int main(int argc, char **argv) {
    @autoreleasepool {
        return UIApplicationMain(argc, argv, nil, NSStringFromClass(SessionProbe.class));
    }
}
