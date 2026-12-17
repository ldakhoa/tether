#import "TSBPrivate.h"

#import <dlfcn.h>
#import <objc/runtime.h>
#import <os/lock.h>

NSErrorDomain const TSBErrorDomain = @"dev.tether.simulator";
NSString *const TSBNoFrontmostApplication = @"The simulator did not report a frontmost application. Is it still starting up?";

NSError *TSBMakeError(TSBErrorCode code, NSString *description, NSError *underlying) {
    NSMutableDictionary *info = [NSMutableDictionary dictionaryWithObject:description forKey:NSLocalizedDescriptionKey];
    if (underlying) {
        info[NSUnderlyingErrorKey] = underlying;
    }
    return [NSError errorWithDomain:TSBErrorDomain code:code userInfo:info];
}

NSError *TSBErrorFromException(NSException *exception, NSString *context) {
    NSString *reason = exception.reason ?: exception.name;
    return TSBMakeError(TSBErrorException, [NSString stringWithFormat:@"%@ raised an exception: %@", context, reason], nil);
}

BOOL TSBRequireInstanceMethods(NSString *className, NSArray<NSString *> *selectors, NSError **error) {
    Class cls = NSClassFromString(className);
    if (!cls) {
        if (error) {
            *error = TSBMakeError(TSBErrorAPIMismatch, [NSString stringWithFormat:@"The private class %@ is missing.", className], nil);
        }
        return NO;
    }
    for (NSString *name in selectors) {
        if (![cls instancesRespondToSelector:NSSelectorFromString(name)]) {
            if (error) {
                *error = TSBMakeError(TSBErrorAPIMismatch, [NSString stringWithFormat:@"%@ no longer responds to %@.", className, name], nil);
            }
            return NO;
        }
    }
    return YES;
}

BOOL TSBRequireObjectResponds(id object, NSArray<NSString *> *selectors, NSString *context, NSError **error) {
    if (!object) {
        if (error) {
            *error = TSBMakeError(TSBErrorAPIMismatch, [NSString stringWithFormat:@"%@ is missing.", context], nil);
        }
        return NO;
    }
    for (NSString *name in selectors) {
        if (![object respondsToSelector:NSSelectorFromString(name)]) {
            if (error) {
                *error = TSBMakeError(TSBErrorAPIMismatch,
                                      [NSString stringWithFormat:@"%@ (%@) no longer responds to %@.", context, NSStringFromClass([object class]), name], nil);
            }
            return NO;
        }
    }
    return YES;
}

static os_unfair_lock gLoadLock = OS_UNFAIR_LOCK_INIT;
static BOOL gLoaded = NO;
static void *gSimulatorKitHandle = NULL;

void *TSBSimulatorKitHandle(void) {
    os_unfair_lock_lock(&gLoadLock);
    void *handle = gSimulatorKitHandle;
    os_unfair_lock_unlock(&gLoadLock);
    return handle;
}

static void *TSBOpen(NSString *path, NSError **error) {
    // System frameworks exist only in the dyld shared cache, so only check other paths on disk.
    if (![path hasPrefix:@"/System/"] && ![[NSFileManager defaultManager] fileExistsAtPath:path]) {
        if (error) {
            *error = TSBMakeError(TSBErrorFrameworkUnavailable, [NSString stringWithFormat:@"%@ does not exist.", path], nil);
        }
        return NULL;
    }
    void *handle = dlopen(path.fileSystemRepresentation, RTLD_NOW | RTLD_GLOBAL);
    if (!handle) {
        const char *reason = dlerror();
        if (error) {
            *error = TSBMakeError(TSBErrorFrameworkUnavailable,
                                  [NSString stringWithFormat:@"Could not load %@: %s", path.lastPathComponent, reason ?: "unknown error"], nil);
        }
    }
    return handle;
}

NSString *TSBSimulatorKitPath(NSString *developerDirectory) {
    NSString *contents = [developerDirectory stringByDeletingLastPathComponent];
    for (NSString *container in @[@"SharedFrameworks", @"Frameworks", @"PrivateFrameworks",
                                   @"Developer/Library/PrivateFrameworks", @"Developer/Library/Frameworks",
                                   @"Developer/Applications/Simulator.app/Contents/Frameworks"]) {
        NSString *directory = [contents stringByAppendingPathComponent:container];
        NSString *framework = [directory stringByAppendingPathComponent:@"SimulatorKit.framework"];
        for (NSString *binary in @[@"SimulatorKit", @"Versions/Current/SimulatorKit", @"Versions/A/SimulatorKit"]) {
            NSString *path = [framework stringByAppendingPathComponent:binary];
            BOOL isDirectory = NO;
            if ([NSFileManager.defaultManager fileExistsAtPath:path isDirectory:&isDirectory] && !isDirectory) {
                return path;
            }
        }
    }
    return nil;
}

BOOL TSBLoadFrameworks(NSString *developerDirectory, NSError **error) {
    os_unfair_lock_lock(&gLoadLock);
    BOOL loaded = gLoaded;
    os_unfair_lock_unlock(&gLoadLock);
    if (loaded) {
        return YES;
    }

    // CoreSimulator first: SimulatorKit links against it.
    if (!TSBOpen(@"/Library/Developer/PrivateFrameworks/CoreSimulator.framework/CoreSimulator", error)) {
        return NO;
    }
    NSString *path = TSBSimulatorKitPath(developerDirectory);
    if (!path) {
        if (error) *error = TSBMakeError(TSBErrorFrameworkUnavailable, @"SimulatorKit is missing from the selected Xcode.", nil);
        return NO;
    }
    void *simulatorKit = TSBOpen(path, error);
    if (!simulatorKit) {
        return NO;
    }
    // Only the UI tree needs this one; without it the AX code reports its classes missing.
    TSBOpen(@"/System/Library/PrivateFrameworks/AccessibilityPlatformTranslation.framework/AccessibilityPlatformTranslation", NULL);

    os_unfair_lock_lock(&gLoadLock);
    gLoaded = YES;
    gSimulatorKitHandle = simulatorKit;
    os_unfair_lock_unlock(&gLoadLock);
    return YES;
}
