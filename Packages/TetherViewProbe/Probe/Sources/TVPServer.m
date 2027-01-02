// How the probe starts and talks: it listens on a Unix-domain socket in the directory Tether
// named, answers framed JSON requests one at a time per connection, and does nothing else.
//
// The library is inert unless both TETHER_VIEWPROBE_DIR and TETHER_VIEWPROBE_BUNDLE_ID are set
// and the bundle id matches the app it was loaded into. Until a client connects it only waits in
// accept(2) on its own thread; UIKit is touched only to answer a request, on the main thread.

#import "TVPProbe.h"

#import <errno.h>
#import <fcntl.h>
#import <os/log.h>
#import <stdatomic.h>
#import <sys/socket.h>
#import <sys/stat.h>
#import <sys/un.h>
#import <unistd.h>

os_log_t TVPLog(void);

/// Requests are small; anything larger is refused.
static const uint32_t TVPMaximumRequestBytes = 1 << 20;
static pid_t TVPTypingHost;
/// Connections served at once. Each has its own thread.
static const int TVPMaximumConnections = 4;
/// A connection that sends nothing for this long is closed.
static const int TVPIdleSeconds = 300;
/// How long a request waits for the main thread to start its work.
static const NSTimeInterval TVPMainThreadTimeout = 5;
static const NSInteger TVPDefaultLayerMaxPixels = 2048;
static const NSInteger TVPDefaultScreenMaxPixels = 4096;
static const NSInteger TVPHardMaxPixels = 8192;

static atomic_int TVPConnectionCount;
static char TVPSocketPath[sizeof(((struct sockaddr_un *)0)->sun_path)];
static char TVPInfoPath[1024];

// MARK: Replies

/// What a request produced: a result (with an optional binary attachment) or an error.
@interface TVPReply : NSObject
@property (nonatomic, nullable) NSDictionary *result;
@property (nonatomic, nullable) NSData *attachment;
@property (nonatomic, nullable) NSError *error;
/// Close the connection after sending (a failed handshake).
@property (nonatomic) BOOL closeAfterSending;
@end

@implementation TVPReply
+ (instancetype)result:(NSDictionary *)result attachment:(NSData *)attachment {
    TVPReply *reply = [TVPReply new];
    reply.result = result;
    reply.attachment = attachment;
    return reply;
}
+ (instancetype)error:(NSError *)error {
    TVPReply *reply = [TVPReply new];
    reply.error = error;
    return reply;
}
@end

// MARK: Socket I/O

static BOOL TVPReadAll(int fd, void *buffer, size_t length) {
    uint8_t *bytes = buffer;
    size_t done = 0;
    while (done < length) {
        ssize_t count = read(fd, bytes + done, length - done);
        if (count > 0) {
            done += (size_t)count;
        } else if (count < 0 && errno == EINTR) {
            continue;
        } else {
            return NO;  // closed, idle timeout or error
        }
    }
    return YES;
}

/// Writes everything or fails. A peer that has gone must never raise SIGPIPE, which would kill the
/// app: the socket has SO_NOSIGPIPE, and every write also passes MSG_NOSIGNAL. (A client that gave
/// up on an app while iOS had it suspended leaves a closed connection behind, which the app only
/// reaches when it is resumed.)
static BOOL TVPWriteAll(int fd, const void *buffer, size_t length) {
    const uint8_t *bytes = buffer;
    size_t done = 0;
    while (done < length) {
        ssize_t count = send(fd, bytes + done, length - done, MSG_NOSIGNAL);
        if (count > 0) {
            done += (size_t)count;
        } else if (count < 0 && errno == EINTR) {
            continue;
        } else {
            return NO;
        }
    }
    return YES;
}

/// Sends one frame: body length, JSON length, JSON, attachment (all lengths big-endian).
static BOOL TVPSendFrame(int fd, NSDictionary *message, NSData *attachment) {
    NSError *error = nil;
    NSData *json = [NSJSONSerialization isValidJSONObject:message]
        ? [NSJSONSerialization dataWithJSONObject:message options:0 error:&error]
        : nil;
    if (!json) {
        os_log_error(TVPLog(), "Could not encode a reply: %{public}@", error.localizedDescription ?: @"not JSON");
        NSDictionary *fallback = @{
            @"id": message[@"id"] ?: @0,
            @"error": @{@"code": @"internal", @"message": @"The probe could not encode its reply."},
        };
        json = [NSJSONSerialization dataWithJSONObject:fallback options:0 error:NULL];
        attachment = nil;
    }
    uint64_t total = 4 + (uint64_t)json.length + (uint64_t)attachment.length;
    if (total > UINT32_MAX) return NO;
    uint32_t header[2] = {htonl((uint32_t)total), htonl((uint32_t)json.length)};
    return TVPWriteAll(fd, header, sizeof header) && TVPWriteAll(fd, json.bytes, json.length)
        && (attachment.length == 0 || TVPWriteAll(fd, attachment.bytes, attachment.length));
}

static BOOL TVPSendReply(int fd, id requestID, TVPReply *reply) {
    NSMutableDictionary *message = [NSMutableDictionary dictionary];
    message[@"id"] = requestID ?: @0;
    if (reply.error) {
        NSMutableDictionary *error = [NSMutableDictionary dictionary];
        error[@"code"] = TVPErrorCode(reply.error);
        error[@"message"] = reply.error.localizedDescription ?: @"Unknown error.";
        NSDictionary *supported = reply.error.userInfo[@"supported"];
        if (supported) error[@"supported"] = supported;
        message[@"error"] = error;
        return TVPSendFrame(fd, message, nil);
    }
    message[@"result"] = reply.result ?: @{};
    return TVPSendFrame(fd, message, reply.attachment);
}

// MARK: Requests

static NSDictionary *TVPAppInfo(void) {
    NSBundle *bundle = NSBundle.mainBundle;
    NSMutableDictionary *info = [NSMutableDictionary dictionary];
    info[@"processID"] = @(getpid());
    info[@"bundleIdentifier"] = bundle.bundleIdentifier ?: @"";
    NSString *name = [bundle objectForInfoDictionaryKey:@"CFBundleDisplayName"]
        ?: [bundle objectForInfoDictionaryKey:@"CFBundleName"];
    if ([name isKindOfClass:NSString.class]) info[@"name"] = name;
    NSString *version = [bundle objectForInfoDictionaryKey:@"CFBundleShortVersionString"];
    if ([version isKindOfClass:NSString.class]) info[@"version"] = version;
    NSString *build = [bundle objectForInfoDictionaryKey:@"CFBundleVersion"];
    if ([build isKindOfClass:NSString.class]) info[@"build"] = build;
    const char *udid = getenv("SIMULATOR_UDID");
    if (udid) info[@"simulatorUDID"] = @(udid);
    NSString *os = NSProcessInfo.processInfo.operatingSystemVersionString;
    if (os) info[@"osVersion"] = os;
    const char *model = getenv("SIMULATOR_MODEL_IDENTIFIER");
    if (model) info[@"deviceModel"] = @(model);
    return info;
}

static NSInteger TVPInteger(NSDictionary *params, NSString *key, NSInteger fallback) {
    id value = params[key];
    return [value isKindOfClass:NSNumber.class] ? [value integerValue] : fallback;
}

static BOOL TVPBool(NSDictionary *params, NSString *key, BOOL fallback) {
    id value = params[key];
    return [value isKindOfClass:NSNumber.class] ? [value boolValue] : fallback;
}

static uint64_t TVPIdentifierParameter(NSDictionary *params) {
    id value = params[@"id"];
    return [value isKindOfClass:NSNumber.class] ? [value unsignedLongLongValue] : 0;
}

static NSError *TVPBusyError(void) {
    return TVPMakeError(@"mainThreadBusy",
        [NSString stringWithFormat:@"The app's main thread did not respond within %.0f seconds.", TVPMainThreadTimeout]);
}

static TVPReply *TVPHello(NSDictionary *params, NSInteger *agreedVersion) {
    NSDictionary *wanted = [params[@"protocol"] isKindOfClass:NSDictionary.class] ? params[@"protocol"] : @{};
    NSInteger clientMinimum = TVPInteger(wanted, @"min", 1);
    NSInteger clientMaximum = TVPInteger(wanted, @"max", clientMinimum);
    NSInteger version = MIN(clientMaximum, TVPProtocolMaximum);
    NSDictionary *supported = @{@"min": @(TVPProtocolMinimum), @"max": @(TVPProtocolMaximum)};
    if (version < MAX(clientMinimum, TVPProtocolMinimum)) {
        NSError *error = [NSError errorWithDomain:@"dev.tether.viewprobe" code:1 userInfo:@{
            @"code": @"versionMismatch",
            @"supported": supported,
            NSLocalizedDescriptionKey: [NSString stringWithFormat:
                @"The probe speaks protocol versions %ld to %ld; the client asked for %ld to %ld.",
                (long)TVPProtocolMinimum, (long)TVPProtocolMaximum, (long)clientMinimum, (long)clientMaximum],
        }];
        TVPReply *reply = [TVPReply error:error];
        reply.closeAfterSending = YES;
        return reply;
    }
    *agreedVersion = version;
    NSMutableDictionary *result = [TVPAppInfo() mutableCopy];
    result[@"protocol"] = @(version);
    result[@"supported"] = supported;
    if (TVPTypingHost) {
        result[@"typingOnly"] = @YES;
        return [TVPReply result:result attachment:nil];
    }
    __block NSDictionary *snapshot = nil;
    // A short wait, well inside a client's hello timeout: the hello answers even when the main
    // thread is busy (an app still launching, say), with the state "busy".
    if (TVPRunOnMain(0.25, ^{ snapshot = TVPApplicationSnapshot(); })) {
        [result addEntriesFromDictionary:snapshot ?: @{}];
    } else {
        result[@"state"] = @"busy";
    }
    return [TVPReply result:result attachment:nil];
}

/// An image result. `extra` adds keys to it, such as `sublayers` for a group image.
static TVPReply *TVPImageReply(UIImage *image, NSError *error, NSDictionary *extra) {
    if (!image) return [TVPReply error:error ?: TVPMakeError(@"internal", @"Rendering failed.")];
    // Encoding happens on this connection's thread, not the main thread.
    NSData *png = TVPPNGData(image);
    if (!png) return [TVPReply error:TVPMakeError(@"internal", @"The image could not be encoded as PNG.")];
    CGImageRef cgImage = image.CGImage;
    NSMutableDictionary *result = [@{
        @"format": @"png",
        @"width": @(CGImageGetWidth(cgImage)),
        @"height": @(CGImageGetHeight(cgImage)),
        @"scale": TVPNumber(image.scale),
    } mutableCopy];
    if (extra) [result addEntriesFromDictionary:extra];
    return [TVPReply result:result attachment:png];
}

static BOOL TVPAllowsEdit(id<UITextInput> input, UITextRange *selection, NSString *text, BOOL field) {
    NSInteger start = [input offsetFromPosition:input.beginningOfDocument toPosition:selection.start];
    NSInteger count = [input offsetFromPosition:selection.start toPosition:selection.end];
    if (start < 0 || count < 0) return NO;
    NSRange range = NSMakeRange(start, count);
    if (field) {
        UITextField *target = (UITextField *)input;
        id<UITextFieldDelegate> delegate = target.delegate;
        if (@available(iOS 26.0, *)) {
            if ([delegate respondsToSelector:@selector(textField:shouldChangeCharactersInRanges:replacementString:)])
                return [delegate textField:target shouldChangeCharactersInRanges:@[[NSValue valueWithRange:range]] replacementString:text];
        }
        return ![delegate respondsToSelector:@selector(textField:shouldChangeCharactersInRange:replacementString:)] ||
            [delegate textField:target shouldChangeCharactersInRange:range replacementString:text];
    }
    UITextView *target = (UITextView *)input;
    id<UITextViewDelegate> delegate = target.delegate;
    if (@available(iOS 26.0, *)) {
        if ([delegate respondsToSelector:@selector(textView:shouldChangeTextInRanges:replacementText:)])
            return [delegate textView:target shouldChangeTextInRanges:@[[NSValue valueWithRange:range]] replacementText:text];
    }
    return ![delegate respondsToSelector:@selector(textView:shouldChangeTextInRange:replacementText:)] ||
        [delegate textView:target shouldChangeTextInRange:range replacementText:text];
}

static NSNumber *TVPFlutterClient(UIView *view) {
    if (![view respondsToSelector:NSSelectorFromString(@"textInputClient")]) return nil;
    id client = [view valueForKey:@"textInputClient"];
    return [client isKindOfClass:NSNumber.class] && [client integerValue] > 0 ? client : nil;
}

static NSString *TVPInputValue(id<UITextInput> input) {
    UITextRange *range = [input textRangeFromPosition:input.beginningOfDocument toPosition:input.endOfDocument];
    return range ? [[input textInRange:range] copy] : nil;
}

// Flutter formatters and React Native controlled values can overwrite UIKit's
// immediate result on the next frame. Observe the original responder only.
static void TVPConfirmFrameworkEdit(UIView *view, UIWindow *window, NSNumber *client, NSString *before,
                                    BOOL same, void (^finish)(NSString *)) {
    id<UITextInput> input = (id<UITextInput>)view;
    dispatch_after(dispatch_time(DISPATCH_TIME_NOW, 200 * NSEC_PER_MSEC), dispatch_get_main_queue(), ^{
        NSString *status = @"unknown";
        @try {
            if (view.isFirstResponder && view.window == window && window.isKeyWindow && !window.hidden &&
                UIApplication.sharedApplication.applicationState == UIApplicationStateActive &&
                !input.markedTextRange && (!client || [client isEqual:TVPFlutterClient(view)])) {
                NSString *after = TVPInputValue(input);
                if (after) status = ![before isEqualToString:after] ? @"changed" : same ? @"identical" : @"unchanged";
            }
        } @catch (NSException *exception) {
            status = @"unknown";
        }
        finish(status);
    });
}

// A replacement is one edit against the original responder. In particular there
// is no empty intermediate value for a delegate to accept before refusing text.
static UITextRange *TVPEditRange(id<UITextInput> input, UITextRange *selection, BOOL replace) {
    if (!selection || !replace) return selection;
    return [input textRangeFromPosition:input.beginningOfDocument toPosition:input.endOfDocument];
}

static void TVPEdit(id<UITextInput> input, UITextRange *range, NSString *text, BOOL replace) {
    if (replace) [input replaceRange:range withText:text];
    else [input insertText:text];
}

static NSString *TVPInsertFlutterText(UIView *view, NSString *text, BOOL replace, void (^finish)(NSString *)) {
    if (![view conformsToProtocol:@protocol(UITextInput)]) return @"unsupported";
    id<UITextInput> input = (id<UITextInput>)view;
    UIWindow *window = view.window;
    NSNumber *client = TVPFlutterClient(view);
    UITextRange *range = TVPEditRange(input, input.selectedTextRange, replace);
    if (!client || !range || input.markedTextRange || !window.isKeyWindow) return @"unavailable";
    NSString *before = TVPInputValue(input);
    if (!before) return @"unavailable";
    BOOL same = [[input textInRange:range] isEqualToString:text];
    TVPEdit(input, range, text, replace);
    TVPConfirmFrameworkEdit(view, window, client, before, same, finish);
    return nil;
}

// Main thread only. A pending check must not keep the field alive.
@interface TVPReplacement : NSObject
@property (nonatomic, weak) UIView *responder;
@property (nonatomic, weak) UIWindow *window;
@property (nonatomic, copy) NSString *focus;
@property (nonatomic) NSNumber *flutterClient;
@property (nonatomic) BOOL web;
@end

@implementation TVPReplacement
@end

static NSString *TVPInsertText(NSString *text, BOOL web, BOOL replace, NSString *focus,
                               BOOL prepare, void (^finish)(NSString *)) {
    // Consume a matching request even if the app lost its window or keyboard focus.
    static TVPReplacement *pending;
    TVPReplacement *expected = nil;
    if (prepare) {
        pending = nil;
    } else if (focus) {
        if (![pending.focus isEqualToString:focus]) return @"unavailable";
        expected = pending;
        pending = nil;
    }
    UIApplication *application = UIApplication.sharedApplication;
    if (application.applicationState != UIApplicationStateActive) return @"unavailable";
    UIWindow *window = nil;
    for (UIScene *scene in application.connectedScenes) {
        if (scene.activationState != UISceneActivationStateForegroundActive || ![scene isKindOfClass:UIWindowScene.class]) continue;
        UIWindow *key = ((UIWindowScene *)scene).keyWindow;
        if (!key) continue;
        if (window) return @"unavailable";
        window = key;
    }
    if (!window || window.hidden) return @"unavailable";
    NSMutableArray<UIView *> *stack = [NSMutableArray arrayWithObject:window];
    for (NSUInteger visited = 0; stack.count && visited < 10000; visited++) {
        UIView *view = stack.lastObject;
        [stack removeLastObject];
        if (!view.isFirstResponder) {
            [stack addObjectsFromArray:view.subviews];
            continue;
        }
        BOOL flutter = [view isKindOfClass:NSClassFromString(@"FlutterTextInputView")];
        if (expected && (expected.responder != view || expected.window != view.window || expected.web != web ||
                         (flutter && ![expected.flutterClient isEqual:TVPFlutterClient(view)]))) return @"unavailable";
        if (prepare) {
            NSNumber *client = flutter ? TVPFlutterClient(view) : nil;
            if (flutter && !client) return @"unavailable";
            pending = [TVPReplacement new];
            pending.responder = view;
            pending.window = view.window;
            pending.focus = focus;
            pending.flutterClient = client;
            pending.web = web;
        }
        if (web && TVPInsertWebText(view, text, replace, focus, prepare, finish)) return nil;
        if (flutter) {
            if (prepare) return @"ready";
            return TVPInsertFlutterText(view, text, replace, finish);
        }
        BOOL field = [view isKindOfClass:UITextField.class];
        if (!field && ![view isKindOfClass:UITextView.class]) return @"unsupported";
        if (field ? !((UITextField *)view).enabled : !((UITextView *)view).editable) return @"refused";
        id<UITextInput> input = (id<UITextInput>)view;
        if (input.markedTextRange || view.window != window) return @"unavailable";
        if (prepare) return @"ready";
        NSString *before = [(field ? ((UITextField *)view).text : ((UITextView *)view).text) copy] ?: @"";
        UITextRange *selection = input.selectedTextRange;
        UITextRange *range = TVPEditRange(input, selection, replace);
        if (!range) return @"unavailable";
        BOOL same = [[input textInRange:range] isEqualToString:text];
        BOOL allowed = TVPAllowsEdit(input, range, text, field);
        NSString *current = (field ? ((UITextField *)view).text : ((UITextView *)view).text) ?: @"";
        if (![before isEqualToString:current]) return @"unknown";
        if (!allowed || (field ? !((UITextField *)view).enabled : !((UITextView *)view).editable)) return @"refused";
        if (!view.isFirstResponder || !window.isKeyWindow || view.window != window || input.markedTextRange ||
            application.applicationState != UIApplicationStateActive || ![selection isEqual:input.selectedTextRange]) return @"unknown";
        TVPEdit(input, range, text, replace);
        if ([view isKindOfClass:NSClassFromString(@"RCTUITextField")] ||
            [view isKindOfClass:NSClassFromString(@"RCTUITextView")]) {
            TVPConfirmFrameworkEdit(view, window, nil, before, same, finish);
            return nil;
        }
        NSString *after = (field ? ((UITextField *)view).text : ((UITextView *)view).text) ?: @"";
        return ![before isEqualToString:after] ? @"changed" : same ? @"identical" : @"unchanged";
    }
    return @"unavailable";
}

static TVPReply *TVPHandle(NSString *method, NSDictionary *params, NSInteger *agreedVersion) {
    if ([method isEqualToString:@"hello"]) return TVPHello(params, agreedVersion);
    if (*agreedVersion == 0) {
        return [TVPReply error:TVPMakeError(@"handshakeRequired", @"Send hello before any other request.")];
    }
    __block NSError *error = nil;
    if (TVPTypingHost) {
        BOOL prepare = [method isEqualToString:@"prepareReplacement"];
        BOOL bound = [method isEqualToString:@"replaceFocusedText"];
        BOOL replace = prepare || bound || [method isEqualToString:@"replaceText"];
        if (!replace && ![method isEqualToString:@"insertText"]) return [TVPReply error:TVPMakeError(@"unknownMethod", @"Typing only.")];
        NSString *focus = nil;
        if (prepare || bound) {
            focus = params[@"focus"];
            if (![focus isKindOfClass:NSString.class] || ![[NSUUID alloc] initWithUUIDString:focus] ||
                (prepare && params[@"text"])) return [TVPReply error:TVPMakeError(@"badRequest", @"Invalid field check.")];
        }
        NSString *text = prepare ? @"" : params[@"text"];
        if (![text isKindOfClass:NSString.class] || (!text.length && !replace) || [text lengthOfBytesUsingEncoding:NSUTF8StringEncoding] > 262144)
            return [TVPReply error:TVPMakeError(@"badRequest", @"Invalid text.")];
        __block NSString *status = @"unknown";
        __block NSString *deferredResult = nil;
        dispatch_semaphore_t completed = dispatch_semaphore_create(0);
        if (!TVPRunOnMain(1, ^{
            @try {
                status = TVPInsertText(text, TVPBool(params, @"web", NO), replace, focus, prepare, ^(NSString *result) {
                    deferredResult = result;
                    dispatch_semaphore_signal(completed);
                });
            } @catch (NSException *exception) {
                status = @"unknown";
            }
        })) return [TVPReply error:TVPBusyError()];
        if (!status) {
            long wait = dispatch_semaphore_wait(completed, dispatch_time(DISPATCH_TIME_NOW, 1500 * NSEC_PER_MSEC));
            status = wait == 0 ? deferredResult : @"unknown";
        }
        return [TVPReply result:@{@"status": status} attachment:nil];
    }
    if ([method isEqualToString:@"hierarchy"]) {
        __block NSDictionary *result = nil;
        if (!TVPRunOnMain(TVPMainThreadTimeout, ^{ result = TVPHierarchy(params, &error); })) return [TVPReply error:TVPBusyError()];
        return result ? [TVPReply result:result attachment:nil] : [TVPReply error:error ?: TVPMakeError(@"internal", @"Reading the hierarchy failed.")];
    }
    if ([method isEqualToString:@"details"]) {
        uint64_t identifier = TVPIdentifierParameter(params);
        __block NSDictionary *result = nil;
        if (!TVPRunOnMain(TVPMainThreadTimeout, ^{ result = TVPDetails(identifier, &error); })) return [TVPReply error:TVPBusyError()];
        return result ? [TVPReply result:result attachment:nil] : [TVPReply error:error ?: TVPMakeError(@"internal", @"Reading the details failed.")];
    }
    if ([method isEqualToString:@"layerImage"]) {
        uint64_t identifier = TVPIdentifierParameter(params);
        NSInteger maxPixels = MIN(MAX(TVPInteger(params, @"maxPixels", TVPDefaultLayerMaxPixels), 16), TVPHardMaxPixels);
        BOOL sublayers = TVPBool(params, @"sublayers", NO);
        __block UIImage *image = nil;
        if (!TVPRunOnMain(TVPMainThreadTimeout, ^{ image = TVPRenderLayer(identifier, maxPixels, sublayers, &error); })) return [TVPReply error:TVPBusyError()];
        // Saying so lets a client tell this probe from an older one, which ignores the flag and
        // draws the layer alone.
        return TVPImageReply(image, error, sublayers ? @{@"sublayers": @YES} : nil);
    }
    if ([method isEqualToString:@"screenshot"]) {
        NSInteger maxPixels = MIN(MAX(TVPInteger(params, @"maxPixels", TVPDefaultScreenMaxPixels), 16), TVPHardMaxPixels);
        __block UIImage *image = nil;
        if (!TVPRunOnMain(TVPMainThreadTimeout, ^{ image = TVPRenderScreen(maxPixels, &error); })) return [TVPReply error:TVPBusyError()];
        return TVPImageReply(image, error, nil);
    }
    return [TVPReply error:TVPMakeError(@"unknownMethod", [NSString stringWithFormat:@"The probe does not know the request “%@”.", method])];
}

// MARK: Connections

static void TVPServe(int fd) {
    struct timeval idle = {TVPIdleSeconds, 0};
    setsockopt(fd, SOL_SOCKET, SO_RCVTIMEO, &idle, sizeof idle);
    struct timeval sending = {30, 0};
    setsockopt(fd, SOL_SOCKET, SO_SNDTIMEO, &sending, sizeof sending);
    NSInteger agreedVersion = 0;
    for (;;) {
        @autoreleasepool {
            uint32_t header = 0;
            if (!TVPReadAll(fd, &header, sizeof header)) break;
            uint32_t length = ntohl(header);
            if (length < 4 || length > TVPMaximumRequestBytes) {
                NSString *message = length < 4 ? @"A frame is shorter than its JSON length field."
                                               : @"The request is larger than the probe accepts (1 MiB).";
                TVPSendReply(fd, @0, [TVPReply error:TVPMakeError(length < 4 ? @"badFrame" : @"frameTooLarge", message)]);
                break;
            }
            NSMutableData *body = [NSMutableData dataWithLength:length];
            if (!TVPReadAll(fd, body.mutableBytes, length)) break;
            uint32_t jsonLength = 0;
            memcpy(&jsonLength, body.bytes, sizeof jsonLength);
            jsonLength = ntohl(jsonLength);
            if (jsonLength > length - 4) {
                TVPSendReply(fd, @0, [TVPReply error:TVPMakeError(@"badFrame", @"The JSON length is larger than the frame.")]);
                break;
            }
            NSData *json = [body subdataWithRange:NSMakeRange(4, jsonLength)];
            id request = [NSJSONSerialization JSONObjectWithData:json options:0 error:NULL];
            id requestID = [request isKindOfClass:NSDictionary.class] ? request[@"id"] : nil;
            if (![requestID isKindOfClass:NSNumber.class]) requestID = @0;
            NSString *method = [request isKindOfClass:NSDictionary.class] ? request[@"method"] : nil;
            NSDictionary *params = [request isKindOfClass:NSDictionary.class] ? request[@"params"] : nil;
            if (![params isKindOfClass:NSDictionary.class]) params = @{};
            TVPReply *reply = nil;
            if (![method isKindOfClass:NSString.class]) {
                reply = [TVPReply error:TVPMakeError(@"badRequest", @"A request needs an id and a method.")];
            } else {
                @try {
                    reply = TVPHandle(method, params, &agreedVersion);
                } @catch (NSException *exception) {
                    os_log_error(TVPLog(), "%{public}@ raised %{public}@: %{public}@", method, exception.name, exception.reason);
                    reply = [TVPReply error:TVPMakeError(@"internal",
                        [NSString stringWithFormat:@"The probe failed while answering %@ (%@).", method, exception.name])];
                }
            }
            if (!TVPSendReply(fd, requestID, reply) || reply.closeAfterSending) break;
        }
    }
    close(fd);
}

static void TVPAcceptLoop(int listener) {
    for (;;) {
        int fd = accept(listener, NULL, NULL);
        if (fd < 0) {
            if (errno != EINTR && errno != ECONNABORTED) usleep(100 * 1000);
            continue;
        }
        fcntl(fd, F_SETFD, FD_CLOEXEC);
        // setsockopt fails with EINVAL when the peer has already closed (a connection that waited
        // in the backlog while the app was suspended); there is nobody to answer then.
        int one = 1;
        if (setsockopt(fd, SOL_SOCKET, SO_NOSIGPIPE, &one, sizeof one) != 0) {
            close(fd);
            continue;
        }
        // Only the Mac user who launched the app may talk to it. The directory is already private
        // to that user; this checks the peer as well.
        uid_t uid = (uid_t)-1;
        gid_t gid = (gid_t)-1;
        if (getpeereid(fd, &uid, &gid) != 0 || uid != geteuid()) {
            os_log_error(TVPLog(), "Refused a connection from another user");
            close(fd);
            continue;
        }
        if (TVPTypingHost) {
            pid_t peer = 0;
            socklen_t length = sizeof peer;
            if (getsockopt(fd, SOL_LOCAL, LOCAL_PEERPID, &peer, &length) || peer != TVPTypingHost) {
                close(fd);
                continue;
            }
        }
        if (atomic_fetch_add(&TVPConnectionCount, 1) >= TVPMaximumConnections) {
            atomic_fetch_sub(&TVPConnectionCount, 1);
            TVPSendReply(fd, @0, [TVPReply error:TVPMakeError(@"tooManyConnections",
                [NSString stringWithFormat:@"The probe serves at most %d connections at once.", TVPMaximumConnections])]);
            close(fd);
            continue;
        }
        NSThread *thread = [[NSThread alloc] initWithBlock:^{
            TVPServe(fd);
            atomic_fetch_sub(&TVPConnectionCount, 1);
        }];
        thread.name = @"dev.tether.viewprobe.connection";
        [thread start];
    }
}

// MARK: Starting

static void TVPRemoveFiles(void) {
    if (TVPSocketPath[0]) unlink(TVPSocketPath);
    if (TVPInfoPath[0]) unlink(TVPInfoPath);
}

/// Writes `<pid>.json` next to the socket, so Tether can name the app even while iOS has
/// suspended it and nothing answers on the socket.
static BOOL TVPWriteInfoFile(NSString *path) {
    NSMutableDictionary *info = [TVPAppInfo() mutableCopy];
    info[@"protocol"] = @{@"min": @(TVPProtocolMinimum), @"max": @(TVPProtocolMaximum)};
    info[@"startedAt"] = @((long long)NSDate.date.timeIntervalSince1970);
    NSData *data = [NSJSONSerialization dataWithJSONObject:info options:0 error:NULL];
    return data && [data writeToFile:path options:NSDataWritingAtomic error:NULL];
}

static void TVPStart(NSString *directory, NSString *expectedBundleID) {
    NSString *bundleID = NSBundle.mainBundle.bundleIdentifier;
    if (![bundleID isEqualToString:expectedBundleID]) {
        // A process that inherited the environment (a helper the app spawned, say): stay inert.
        return;
    }
    struct stat info;
    if (lstat(directory.fileSystemRepresentation, &info) != 0 || !S_ISDIR(info.st_mode) || info.st_uid != geteuid()
        || (info.st_mode & 077) != 0) {
        os_log_error(TVPLog(), "Not starting: %{public}@ is not a directory private to this user", directory);
        return;
    }
    pid_t pid = getpid();
    NSString *socketPath = [directory stringByAppendingPathComponent:[NSString stringWithFormat:@"%d.sock", pid]];
    NSString *infoPath = [directory stringByAppendingPathComponent:[NSString stringWithFormat:@"%d.json", pid]];
    const char *path = socketPath.fileSystemRepresentation;
    if (strlen(path) >= sizeof TVPSocketPath || strlen(infoPath.fileSystemRepresentation) >= sizeof TVPInfoPath) {
        os_log_error(TVPLog(), "Not starting: the socket path %{public}@ is too long", socketPath);
        return;
    }
    int listener = socket(AF_UNIX, SOCK_STREAM, 0);
    if (listener < 0) return;
    fcntl(listener, F_SETFD, FD_CLOEXEC);
    struct sockaddr_un address;
    memset(&address, 0, sizeof address);
    address.sun_family = AF_UNIX;
    strlcpy(address.sun_path, path, sizeof address.sun_path);
    address.sun_len = (unsigned char)SUN_LEN(&address);
    unlink(path);  // left by an earlier process with the same pid
    // The info file first: whoever finds the socket can read it straight away.
    if (!TVPTypingHost) TVPWriteInfoFile(infoPath);
    if (bind(listener, (struct sockaddr *)&address, sizeof address) != 0) {
        os_log_error(TVPLog(), "Not starting: bind failed (%{darwin.errno}d)", errno);
        close(listener);
        unlink(infoPath.fileSystemRepresentation);
        return;
    }
    chmod(path, 0600);
    if (listen(listener, 8) != 0) {
        close(listener);
        unlink(path);
        unlink(infoPath.fileSystemRepresentation);
        return;
    }
    strlcpy(TVPSocketPath, path, sizeof TVPSocketPath);
    strlcpy(TVPInfoPath, infoPath.fileSystemRepresentation, sizeof TVPInfoPath);
    atexit(TVPRemoveFiles);
    os_log(TVPLog(), "Listening at %{public}@", socketPath);
    NSThread *thread = [[NSThread alloc] initWithBlock:^{ TVPAcceptLoop(listener); }];
    thread.name = @"dev.tether.viewprobe.listener";
    [thread start];
}

__attribute__((constructor)) static void TVPInitialize(void) {
    const char *directory = getenv("TETHER_VIEWPROBE_DIR");
    const char *bundleID = getenv("TETHER_VIEWPROBE_BUNDLE_ID");
    if (directory == NULL || directory[0] == 0 || bundleID == NULL || bundleID[0] == 0) return;
    NSString *directoryString = [NSString stringWithUTF8String:directory];
    NSString *bundleString = [NSString stringWithUTF8String:bundleID];
    if (!directoryString || !bundleString) return;
    const char *typingHost = getenv("TETHER_VIEWPROBE_TYPING_HOST");
    if (typingHost) {
        TVPTypingHost = [NSString stringWithUTF8String:typingHost].intValue;
        if (TVPTypingHost <= 0) return;
    }
    // Leave the loader's initializer quickly; set up on a background queue.
    dispatch_async(dispatch_get_global_queue(QOS_CLASS_UTILITY, 0), ^{ TVPStart(directoryString, bundleString); });
}
