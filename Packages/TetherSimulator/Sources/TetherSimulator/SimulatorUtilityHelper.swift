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
    /// each store, and for each notification bundle. Never grant access to all apps.
    enum Scope {
        case contacts
        case photos
        case notifications(String)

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
                    return 0;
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
}
