#import "TSBPrivate.h"

#import <dlfcn.h>

// What libsandbox hands back; only the bytes matter here.
typedef struct {
    char *builtin;
    void *bytes;
    size_t size;
} TSBSandboxProfile;

NSData *TSBCompileSandboxProfile(NSString *profile, NSError **error) {
    static TSBSandboxProfile *(*compile)(const char *, void *, char **);
    static void (*freeProfile)(TSBSandboxProfile *);
    static void (*freeError)(char *);
    static dispatch_once_t once;
    dispatch_once(&once, ^{
        void *library = dlopen("/usr/lib/libsandbox.1.dylib", RTLD_LAZY | RTLD_LOCAL);
        if (!library) return;
        compile = dlsym(library, "sandbox_compile_string");
        freeProfile = dlsym(library, "sandbox_free_profile");
        freeError = dlsym(library, "sandbox_free_error");
    });
    if (!compile || !freeProfile) {
        if (error) *error = TSBMakeError(TSBErrorAPIMismatch, @"This macOS has no compiler for sandbox profiles that Tether knows.", nil);
        return nil;
    }
    char *message = NULL;
    TSBSandboxProfile *compiled = compile(profile.UTF8String, NULL, &message);
    if (!compiled || !compiled->bytes || compiled->size == 0) {
        NSString *reason = message ? @(message) : nil;
        if (message && freeError) freeError(message);
        if (compiled) freeProfile(compiled);
        if (error) *error = TSBMakeError(TSBErrorOperationFailed, reason ?: @"The sandbox profile does not compile.", nil);
        return nil;
    }
    NSData *data = [NSData dataWithBytes:compiled->bytes length:compiled->size];
    freeProfile(compiled);
    return data;
}

int TSBProcessIsSandboxed(pid_t pid) {
    static int (*check)(pid_t, const char *, int, ...);
    static dispatch_once_t once;
    dispatch_once(&once, ^{
        check = dlsym(RTLD_DEFAULT, "sandbox_check");
    });
    if (!check) return -1;
    int answer = check(pid, NULL, 0);
    return answer == 1 ? 1 : answer == 0 ? 0 : -1;
}
