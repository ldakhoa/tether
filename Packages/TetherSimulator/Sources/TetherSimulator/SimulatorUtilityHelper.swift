import Foundation
import TetherCore

/// A command-line program built with the simulator SDK and launched only by simctl spawn.
/// Use the guest frameworks so their daemons own the transactions and update their caches.
enum SimulatorUtilityHelper: NetworkRouteBinary {
    static let fileName = "TetherSimulatorUtility"
    static let cacheDirectory = Tether.applicationSupportDirectory.appending(path: "SimulatorUtilities", directoryHint: .isDirectory)
    static let compilerArguments = [
        "--sdk", "iphonesimulator", "clang", "-fobjc-arc", "-Os", "-Werror",
        "-arch", "arm64", "-arch", "x86_64", "-mios-simulator-version-min=15.0",
        "-framework", "Foundation", "-framework", "Contacts", "-framework", "Photos", "-framework", "UserNotifications",
    ]

    /// The simulator reads entitlements from a Mach-O section. Build a separate program for
    /// each store, and for each notification bundle. Never grant access to all apps: only the
    /// right to change notification settings has no form for one app.
    enum Scope {
        case contacts
        case photos
        case notifications(String)
        case notificationSettings

        var source: String {
            get throws {
                let entitlements: [String: [String]]
                let operation: String
                switch self {
                case .contacts:
                    entitlements = ["com.apple.private.tcc.allow": ["kTCCServiceAddressBook"]]
                    operation = SimulatorUtilityHelper.contacts
                case .photos:
                    entitlements = ["com.apple.private.tcc.allow": ["kTCCServicePhotos"]]
                    operation = SimulatorUtilityHelper.photos
                case .notifications(let bundleID):
                    entitlements = ["com.apple.private.usernotifications.bundle-identifiers": [bundleID]]
                    operation = SimulatorUtilityHelper.notifications
                case .notificationSettings:
                    entitlements = ["com.apple.private.usernotifications.settings": ["read", "write"]]
                    operation = SimulatorUtilityHelper.notificationSettings
                }
                let plist = try PropertyListSerialization.data(fromPropertyList: entitlements, format: .xml, options: 0)
                // Only decimal bytes enter the compiler input, even for a caller-supplied ID.
                let bytes = plist.map(String.init).joined(separator: ",")
                return """
                    __attribute__((used, section("__TEXT,__entitlements")))
                    static const unsigned char permissions[] = {\(bytes)};
                    \(SimulatorUtilityHelper.source)
                    \(operation)
                    """
            }
        }
    }

    /// Runs one action in the simulator and returns the JSON it printed.
    static func run(
        _ scope: Scope, action: String, in guest: SimulatorGuest, directory: URL = cacheDirectory, operation: String
    ) async throws -> ProcessOutput {
        let binary = try await ensureBuilt(
            in: directory, developerDirectory: guest.simctl.developerDirectory, source: scope.source)
        return try await guest.spawn([binary.path, guest.udid, action], timeout: .seconds(120), operation: operation)
    }

    /// Has iOS change the notification settings of `apps` at once. False when this iOS version has
    /// no way to do that.
    static func changeNotificationSettings(
        _ change: NotificationSettingsChange, of apps: [String], in guest: SimulatorGuest,
        directory: URL = cacheDirectory
    ) async throws -> Bool {
        // The program takes one app per line.
        guard apps.allSatisfy({ !$0.contains(where: \.isNewline) }) else {
            throw DeviceError.operationFailed("A bundle identifier is one line of text.")
        }
        let output = try await run(
            .notificationSettings, action: ([change.rawValue] + apps).joined(separator: "\n"), in: guest,
            directory: directory, operation: "to change the notification permission")
        return try JSONDecoder().decode([String: Bool].self, from: output.standardOutputData)["changed"] == true
    }

    static let source = #"""
        #import <Foundation/Foundation.h>
        #if !TARGET_OS_IOS || !TARGET_OS_SIMULATOR
        #error This program requires the iOS Simulator SDK.
        #endif

        static id fail(NSString *message) {
            fprintf(stderr, "%s\n", message.UTF8String);
            return nil;
        }

        static id run(NSString *action);

        int main(int argc, const char **argv) {
            @autoreleasepool {
                @try {
                    const char *udid = getenv("SIMULATOR_UDID");
                    if (argc != 3 || !udid || !*udid || strcasecmp(udid, argv[1]) != 0) {
                        fail(@"The utility must run inside the selected simulator.");
                        return 1;
                    }
                    id result = run([NSString stringWithUTF8String:argv[2]]);
                    if (!result) return 1;
                    NSError *error = nil;
                    NSData *json = [NSJSONSerialization dataWithJSONObject:result options:NSJSONWritingSortedKeys error:&error];
                    if (!json) {
                        fail(error.localizedDescription);
                        return 1;
                    }
                    [[NSFileHandle fileHandleWithStandardOutput] writeData:json];
                    // A connection to a daemon can still be at work on another thread, and taking
                    // the libraries down under it crashes the program after its work is done.
                    _exit(0);
                } @catch (NSException *exception) {
                    fail(exception.reason ?: @"The simulator could not perform this operation.");
                    return 1;
                }
            }
        }
        """#

    private static let contacts = #"""
        #import <Contacts/Contacts.h>

        static id run(NSString *action) {
            BOOL clear = [action isEqual:@"contacts_clear"];
            if (!clear && ![action isEqual:@"contacts_list"]) return fail(@"Unknown contacts operation.");
            if ([CNContactStore authorizationStatusForEntityType:CNEntityTypeContacts] != CNAuthorizationStatusAuthorized)
                return fail(@"This simulator did not grant full access to Contacts.");

            CNContactStore *store = [CNContactStore new];
            NSArray *keys = clear ? @[CNContactIdentifierKey] : @[
                CNContactIdentifierKey, CNContactGivenNameKey, CNContactFamilyNameKey,
                CNContactOrganizationNameKey, CNContactPhoneNumbersKey, CNContactEmailAddressesKey
            ];
            CNContactFetchRequest *request = [[CNContactFetchRequest alloc] initWithKeysToFetch:keys];
            // A unified contact may refer to more than one card. Remove each underlying card.
            request.unifyResults = !clear;
            CNSaveRequest *changes = [CNSaveRequest new];
            NSMutableArray *rows = [NSMutableArray array];
            __block NSUInteger count = 0;
            NSError *error = nil;
            BOOL ok = [store enumerateContactsWithFetchRequest:request error:&error usingBlock:^(CNContact *contact, BOOL *stop) {
                count++;
                if (clear) {
                    [changes deleteContact:contact.mutableCopy];
                    return;
                }
                NSMutableArray *phones = [NSMutableArray array];
                for (CNLabeledValue<CNPhoneNumber *> *number in contact.phoneNumbers)
                    [phones addObject:number.value.stringValue];
                NSMutableArray *emails = [NSMutableArray array];
                for (CNLabeledValue<NSString *> *email in contact.emailAddresses)
                    [emails addObject:email.value];
                [rows addObject:@{
                    @"id": contact.identifier, @"given_name": contact.givenName, @"family_name": contact.familyName,
                    @"organization": contact.organizationName, @"phones": phones, @"emails": emails
                }];
            }];
            if (!ok) return fail(error.localizedDescription ?: @"Could not read simulator contacts.");
            if (!clear) return @{@"contacts": rows, @"count": @(count)};
            if (count && ![store executeSaveRequest:changes error:&error])
                return fail(error.localizedDescription ?: @"Could not clear simulator contacts.");
            return @{@"cleared": @(count)};
        }
        """#

    private static let photos = #"""
        #import <Photos/Photos.h>

        static id run(NSString *action) {
            if (![action isEqual:@"photos_clear"]) return fail(@"Unknown photo library operation.");
            if ([PHPhotoLibrary authorizationStatusForAccessLevel:PHAccessLevelReadWrite] != PHAuthorizationStatusAuthorized)
                return fail(@"This simulator did not grant full access to Photos.");

            PHFetchOptions *options = [PHFetchOptions new];
            options.includeHiddenAssets = YES;
            options.includeAllBurstAssets = YES;
            PHFetchResult<PHAsset *> *assets = [PHAsset fetchAssetsWithOptions:options];
            if (!assets) return fail(@"Could not read the simulator photo library.");
            NSUInteger count = assets.count;
            if (count) {
                NSError *error = nil;
                BOOL ok = [[PHPhotoLibrary sharedPhotoLibrary] performChangesAndWait:^{
                    [PHAssetChangeRequest deleteAssets:assets];
                } error:&error];
                if (!ok) return fail(error.localizedDescription ?: @"Could not delete the simulator photos and videos.");
            }
            return @{@"cleared": @(count), @"note": @"Photos may retain items in Recently Deleted."};
        }
        """#

    private static let notifications = #"""
        #import <UserNotifications/UserNotifications.h>

        // The public currentNotificationCenter targets the caller. The simulator's private
        // initializer and synchronous reader let us address only the approved app.
        @interface UNUserNotificationCenter (TetherSimulator)
        - (instancetype)initWithBundleIdentifier:(NSString *)bundleID;
        - (NSString *)bundleIdentifier;
        - (NSArray<UNNotification *> *)deliveredNotifications;
        @end

        static id run(NSString *action) {
            BOOL clear = [action isEqual:@"notifications_clear"];
            if (!clear && ![action isEqual:@"notifications_list"]) return fail(@"Unknown notifications operation.");
            NSData *data = [NSData dataWithBytes:permissions length:sizeof(permissions)];
            NSDictionary *rights = [NSPropertyListSerialization propertyListWithData:data options:0 format:NULL error:NULL];
            NSString *bundleID = [rights[@"com.apple.private.usernotifications.bundle-identifiers"] firstObject];
            if (!bundleID.length || ![UNUserNotificationCenter instancesRespondToSelector:@selector(initWithBundleIdentifier:)])
                return fail(@"This simulator does not support per-app notification access.");
            UNUserNotificationCenter *center = [[UNUserNotificationCenter alloc] initWithBundleIdentifier:bundleID];
            if (![center respondsToSelector:@selector(bundleIdentifier)] || ![center.bundleIdentifier isEqual:bundleID] ||
                ![center respondsToSelector:@selector(deliveredNotifications)])
                return fail(@"Could not open the selected app's notification center on this simulator.");
            NSArray<UNNotification *> *delivered = [center deliveredNotifications];
            if (!delivered) return fail(@"Could not read delivered notifications on this simulator.");
            NSMutableArray *rows = [NSMutableArray array];
            if (!clear) {
                NSISO8601DateFormatter *formatter = [NSISO8601DateFormatter new];
                for (UNNotification *notification in delivered) {
                    UNNotificationContent *content = notification.request.content;
                    [rows addObject:@{
                        @"id": notification.request.identifier, @"date": [formatter stringFromDate:notification.date],
                        @"title": content.title, @"subtitle": content.subtitle, @"body": content.body
                    }];
                }
                return @{@"bundle_id": bundleID, @"notifications": rows, @"count": @(rows.count)};
            }

            // Removal is asynchronous. Check exactly the IDs we removed so new arrivals are safe.
            NSMutableSet *ids = [NSMutableSet set];
            for (UNNotification *notification in delivered) [ids addObject:notification.request.identifier];
            if (ids.count) [center removeDeliveredNotificationsWithIdentifiers:ids.allObjects];
            for (int attempt = 0; attempt < 30; attempt++) {
                NSArray *remaining = [center deliveredNotifications];
                if (!remaining) return fail(@"Could not verify notification removal.");
                BOOL found = NO;
                for (UNNotification *notification in remaining)
                    if ([ids containsObject:notification.request.identifier]) { found = YES; break; }
                if (!found) return @{@"bundle_id": bundleID, @"cleared": @(delivered.count)};
                [NSThread sleepForTimeInterval:0.1];
            }
            return fail(@"The simulator still reports delivered notifications for the selected app.");
        }
        """#

    private static let notificationSettings = #"""
        #import <UserNotifications/UserNotifications.h>
        #import <dlfcn.h>

        // The simulator's Settings app changes notification permissions through this class. The
        // daemon behind it applies a change at once and saves it. It reads its file only when it
        // starts, so an edit of the file would wait for the next start of the simulator.
        @interface NSObject (TetherNotificationSettings)
        + (id)currentNotificationSettingsCenter;
        - (id)notificationSourceWithIdentifier:(NSString *)app;
        - (void)authorizationWithOptions:(NSUInteger)options
            forNotificationSourceIdentifier:(NSString *)app
                      withCompletionHandler:(void (^)(BOOL accepted, NSError *error))handler;
        - (void)revokeAuthorizationForNotificationSourceIdentifier:(NSString *)app
                                             withCompletionHandler:(void (^)(BOOL accepted, NSError *error))handler;
        - (void)replaceNotificationSettings:(id)settings forNotificationSourceIdentifier:(NSString *)app;
        @end

        static id settingsOf(id center, NSString *app) {
            return [[[center notificationSourceWithIdentifier:app] valueForKey:@"sourceSettings"]
                valueForKey:@"notificationSettings"];
        }

        // An app that never asked and was never allowed has no settings to change.
        static BOOL replace(id center, NSString *app, NSDictionary<NSString *, NSNumber *> *values) {
            id settings = [settingsOf(center, app) mutableCopy];
            if (!settings) return YES;
            [settings setValuesForKeysWithDictionary:values];
            [center replaceNotificationSettings:settings forNotificationSourceIdentifier:app];
            // The request has no answer, so look at what the simulator holds now.
            id now = nil;
            for (int attempt = 0; attempt < 30; attempt++) {
                now = settingsOf(center, app);
                if ([[now dictionaryWithValuesForKeys:values.allKeys] isEqual:values]) return YES;
                [NSThread sleepForTimeInterval:0.1];
            }
            // An app that runs can ask for quiet notifications at any time, and iOS allows them
            // without a question. The decision before that is gone all the same.
            return [values[@"authorizationStatus"] isEqual:@(UNAuthorizationStatusNotDetermined)] &&
                [[now valueForKey:@"authorizationStatus"] isEqual:@(UNAuthorizationStatusProvisional)];
        }

        static id run(NSString *action) {
            NSArray<NSString *> *words = [action componentsSeparatedByString:@"\n"];
            NSString *change = words.firstObject;
            NSString *framework = @"/System/Library/PrivateFrameworks/UserNotificationsSettings.framework/UserNotificationsSettings";
            const char *root = getenv("SIMULATOR_ROOT");
            if (!root || !dlopen([@(root) stringByAppendingString:framework].UTF8String, RTLD_NOW))
                dlopen(framework.UTF8String, RTLD_NOW);
            Class type = NSClassFromString(@"UNNotificationSettingsCenter");
            if (![type respondsToSelector:@selector(currentNotificationSettingsCenter)]) return @{@"changed": @NO};
            id center = [type currentNotificationSettingsCenter];
            for (NSString *selector in @[
                     @"notificationSourceWithIdentifier:", @"replaceNotificationSettings:forNotificationSourceIdentifier:",
                     @"authorizationWithOptions:forNotificationSourceIdentifier:withCompletionHandler:",
                     @"revokeAuthorizationForNotificationSourceIdentifier:withCompletionHandler:"
                 ])
                if (![center respondsToSelector:NSSelectorFromString(selector)]) return @{@"changed": @NO};

            NSMutableArray<NSString *> *refused = [NSMutableArray array];
            for (NSString *app in [words subarrayWithRange:NSMakeRange(1, words.count - 1)]) {
                BOOL done = YES;
                BOOL critical = [change isEqual:@"grant_critical"];
                if (critical || [change isEqual:@"grant"] || [change isEqual:@"revoke"]) {
                    dispatch_semaphore_t answered = dispatch_semaphore_create(0);
                    __block BOOL accepted = NO;
                    void (^handler)(BOOL, NSError *) = ^(BOOL answer, NSError *error) {
                        accepted = answer;
                        dispatch_semaphore_signal(answered);
                    };
                    if ([change isEqual:@"revoke"]) {
                        [center revokeAuthorizationForNotificationSourceIdentifier:app withCompletionHandler:handler];
                    } else {
                        UNAuthorizationOptions options = UNAuthorizationOptionBadge | UNAuthorizationOptionSound | UNAuthorizationOptionAlert;
                        [center authorizationWithOptions:options forNotificationSourceIdentifier:app withCompletionHandler:handler];
                    }
                    if (dispatch_semaphore_wait(answered, dispatch_time(DISPATCH_TIME_NOW, 15 * NSEC_PER_SEC)))
                        return fail(@"The simulator did not answer.");
                    if (!accepted)
                        return fail([NSString stringWithFormat:@"iOS has no notification settings for %@. Install the app first.", app]);
                    // Asked for together with the rest, iOS refuses critical alerts to an app
                    // without Apple's entitlement for them.
                    if (critical) done = replace(center, app, @{@"criticalAlertSetting": @(UNNotificationSettingEnabled)});
                } else if ([change isEqual:@"reset"]) {
                    done = replace(center, app, @{
                        @"authorizationStatus": @(UNAuthorizationStatusNotDetermined),
                        @"criticalAlertSetting": @(UNNotificationSettingNotSupported)
                    });
                } else if ([change isEqual:@"revoke_critical"]) {
                    done = replace(center, app, @{@"criticalAlertSetting": @(UNNotificationSettingDisabled)});
                } else if ([change isEqual:@"reset_critical"]) {
                    done = replace(center, app, @{@"criticalAlertSetting": @(UNNotificationSettingNotSupported)});
                } else {
                    return fail(@"Unknown change of the notification settings.");
                }
                if (!done) [refused addObject:app];
            }
            if (refused.count)
                return fail([NSString stringWithFormat:@"iOS did not take the new notification settings of %@.",
                                      [refused componentsJoinedByString:@", "]]);
            return @{@"changed": @YES};
        }
        """#
}

/// What the program of ``SimulatorUtilityHelper/Scope/notificationSettings`` can do for an app.
enum NotificationSettingsChange: String, Sendable {
    case grant
    case grantCritical = "grant_critical"
    case revoke
    /// Back to "not asked yet", so the app can ask again.
    case reset
    case revokeCritical = "revoke_critical"
    case resetCritical = "reset_critical"
}
