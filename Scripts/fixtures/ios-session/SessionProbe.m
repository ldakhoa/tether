#import <UIKit/UIKit.h>
#import <Security/Security.h>
#import <AVFoundation/AVFoundation.h>
#import <CoreLocation/CoreLocation.h>
#import "PrivateNetworkProbe.h"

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

// Only the fixture's cookie jar and a reserved hostname. No network request.
static BOOL checkLoginCookie(BOOL seed) {
    NSHTTPCookieStorage *jar = NSHTTPCookieStorage.sharedHTTPCookieStorage;
    NSURL *url = [NSURL URLWithString:@"https://login.fleet.invalid/account"];
    if (seed) {
        if ([jar cookiesForURL:url].count != 0) return NO;
        NSHTTPCookie *cookie = [NSHTTPCookie cookieWithProperties:@{
            NSHTTPCookieDomain: url.host, NSHTTPCookiePath: @"/",
            NSHTTPCookieName: @"fleet_session", NSHTTPCookieValue: @"synthetic",
            NSHTTPCookieSecure: @"TRUE", NSHTTPCookieExpires: [NSDate dateWithTimeIntervalSinceNow:86400]
        }];
        if (!cookie) return NO;
        [jar setCookie:cookie];
    }
    NSArray<NSHTTPCookie *> *cookies = [jar cookiesForURL:url];
    if (cookies.count != 1 || cookies.firstObject.isSessionOnly || !cookies.firstObject.isSecure) return NO;
    NSDictionary *headers = [NSHTTPCookie requestHeaderFieldsWithCookies:cookies];
    return [headers[@"Cookie"] isEqualToString:@"fleet_session=synthetic"];
}

@interface SessionProbe : UIResponder <UIApplicationDelegate>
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
    // Inspect authorization only. Do not request access or start any sensors.
    AVAuthorizationStatus microphone = [AVCaptureDevice authorizationStatusForMediaType:AVMediaTypeAudio];
    CLAuthorizationStatus location = [CLLocationManager new].authorizationStatus;
    NSArray *args = NSProcessInfo.processInfo.arguments;
    BOOL seed = [args containsObject:@"seed"];
    NSString *result = seed ? @"seed" : [args containsObject:@"reinstall"] ? @"reinstall" : @"resume";
    NSString *status = @"unexpected";
    if (seed && !exists && key == errSecItemNotFound && camera == AVAuthorizationStatusNotDetermined &&
        microphone == AVAuthorizationStatusNotDetermined && location == kCLAuthorizationStatusNotDetermined) {
        query[(__bridge id)kSecValueData] = marker;
        OSStatus added = SecItemAdd((__bridge CFDictionaryRef)query, NULL);
        if (added == errSecSuccess && [marker writeToURL:file atomically:YES]) status = @"seeded-v2";
        else status = [NSString stringWithFormat:@"write %d", (int)added];
    } else if (!seed && exists && key == errSecSuccess && camera == AVAuthorizationStatusAuthorized &&
               microphone == AVAuthorizationStatusDenied && location == kCLAuthorizationStatusAuthorizedWhenInUse &&
               [[NSData dataWithContentsOfURL:file] isEqualToData:marker]) {
        status = @"resumed-v2";
    } else {
        status = [NSString stringWithFormat:@"state %d %d %ld %ld %d",
                  exists, (int)key, (long)camera, (long)microphone, (int)location];
    }
    NSURL *report = [root URLByAppendingPathComponent:result];
    if ([status isEqualToString:(seed ? @"seeded-v2" : @"resumed-v2")]) {
        BOOL privateBoard = [args containsObject:@"private-pasteboard"];
        BOOL privateNetwork = [args containsObject:@"private-network"];
        // UIPasteboard requires a foreground app. Publish a single receipt even
        // if the app becomes active again during the asynchronous cookie flush.
        self.pendingCheck = ^{
            NSString *receipt = [status stringByAppendingString:@"-cookie"];
            if (!checkLoginCookie(seed)) receipt = @"cookie";
            else if (privateBoard) {
                receipt = checkPrivatePasteboard(seed, marker)
                    ? [receipt stringByAppendingString:@"-private"] : @"pasteboard";
            }
            void (^finish)(NSString *) = ^(NSString *result) {
                void (^publish)(void) = ^{
                    [result writeToURL:report atomically:YES encoding:NSUTF8StringEncoding error:NULL];
                };
                // The harness terminates the app as soon as it sees the receipt.
                if (seed) [NSURLSession.sharedSession flushWithCompletionHandler:publish];
                else publish();
            };
            if (privateNetwork && [receipt hasSuffix:@"-private"]) {
                dispatch_async(dispatch_get_global_queue(QOS_CLASS_USER_INITIATED, 0), ^{
                    BOOL counted;
                    NSString *failure = checkPrivateNetwork(seed, &counted);
                    NSString *suffix = seed ? (counted ? @"-network-seeded" : @"-network-pending") : @"-network-retained";
                    finish(failure ?: [receipt stringByAppendingString:suffix]);
                });
            } else {
                finish(receipt);
            }
        };
    } else {
        [status writeToURL:report atomically:YES encoding:NSUTF8StringEncoding error:NULL];
    }
    return YES;
}

@end

@interface ProbeScene : UIResponder <UIWindowSceneDelegate>
@property(nonatomic, strong) UIWindow *window;
@end

@implementation ProbeScene
- (void)scene:(UIScene *)scene willConnectToSession:(UISceneSession *)session
      options:(UISceneConnectionOptions *)options {
    self.window = [[UIWindow alloc] initWithWindowScene:(UIWindowScene *)scene];
    self.window.rootViewController = [UIViewController new];
    [self.window makeKeyAndVisible];
}

- (void)sceneDidBecomeActive:(UIScene *)scene {
    SessionProbe *probe = (SessionProbe *)UIApplication.sharedApplication.delegate;
    void (^check)(void) = probe.pendingCheck;
    probe.pendingCheck = nil;
    if (check) check();
}
@end

int main(int argc, char **argv) {
    @autoreleasepool {
        return UIApplicationMain(argc, argv, nil, NSStringFromClass(SessionProbe.class));
    }
}
