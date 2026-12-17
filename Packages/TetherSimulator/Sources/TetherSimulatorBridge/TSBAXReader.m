#import "TSBPrivate.h"

#import <AppKit/AppKit.h>
#import <fcntl.h>
#import <mach/mach_time.h>
#import <poll.h>

// The Mac's side of the accessibility reader that runs inside the simulator (its program and the
// message format are in SimulatorAccessibilityHelper.swift).
//
// AccessibilityPlatformTranslation asks for one attribute or one hit test at a time. Before a read
// starts, the reader fetches the whole tree in one message, and before a grid of hit tests all of
// its points, and then answers those single requests from what it fetched. A request it did not
// foresee goes to the simulator on its own. Answers live for one read only: nothing on screen is
// ever remembered from an earlier one.

/// Request and attribute numbers of AXPTranslatorRequest.
enum {
    TSBAXPRequestAttribute = 2,
    TSBAXPRequestFrontmostApplication = 4,
    TSBAXPRequestHitTest = 6,
    TSBAXPAttributeChildren = 8,
    TSBAXPAttributeContext = 12,
};

/// The attributes a node is made of, as the translator asks for them.
static NSArray<NSNumber *> *TSBAXPNodeAttributes(void) {
    return @[ @21, @23, @25, @27, @30, @33, @51, @53 ];
}

/// Longest wait for one answer. Less than a read may take, so that a reader that stopped
/// answering leaves time to read the screen through CoreSimulator instead.
static const NSTimeInterval TSBAXReaderPatience = 2;
static const uint32_t TSBAXReaderLargestMessage = 64 << 20;

@implementation TSBAXReader {
    int _input, _output;
    // Everything below belongs to the accessibility queue, once the reader is ready.
    NSMutableData *_received;
    uint32_t _sequence, _answered;
    NSSet<Class> *_classes;
    id _front;
    NSMapTable<id, NSMutableDictionary<NSNumber *, id> *> *_attributes;
    NSMutableDictionary<NSValue *, id> *_hits;
    BOOL _closed;
}

- (instancetype)initWithInput:(int)input output:(int)output {
    self = [super init];
    if (!self) return nil;
    _input = input;
    _output = output;
    _received = [NSMutableData data];
    fcntl(_input, F_SETNOSIGPIPE, 1);
    fcntl(_input, F_SETFD, FD_CLOEXEC);
    fcntl(_output, F_SETFD, FD_CLOEXEC);
    fcntl(_output, F_SETFL, fcntl(_output, F_GETFL) | O_NONBLOCK);
    fcntl(_input, F_SETFL, fcntl(_input, F_GETFL) | O_NONBLOCK);
    return self;
}

- (void)dealloc {
    close(_input);
    close(_output);
}

// MARK: Messages

/// Waits until a descriptor is ready or the deadline passed.
static BOOL TSBAXWaitFor(int descriptor, short events, dispatch_time_t deadline) {
    // A dispatch time counts the ticks of the Mac's clock, which are not nanoseconds on Apple silicon.
    static mach_timebase_info_data_t timebase;
    static dispatch_once_t once;
    dispatch_once(&once, ^{ mach_timebase_info(&timebase); });
    while (true) {
        uint64_t now = dispatch_time(DISPATCH_TIME_NOW, 0);
        uint64_t left = now >= deadline ? 0 : MIN(deadline - now, 60 * NSEC_PER_SEC) * timebase.numer / timebase.denom;
        struct pollfd item = {.fd = descriptor, .events = events};
        int ready = poll(&item, 1, (int)(MIN(left, 60 * NSEC_PER_SEC) / NSEC_PER_MSEC) + (left > 0));
        if (ready > 0) return YES;
        if (ready == 0 && left == 0) return NO;
        if (ready < 0 && errno != EINTR) return NO;
    }
}

- (BOOL)sendMessage:(NSDictionary *)message deadline:(dispatch_time_t)deadline {
    NSError *error = nil;
    NSData *body = [NSKeyedArchiver archivedDataWithRootObject:message requiringSecureCoding:YES error:&error];
    if (!body) {
        if (getenv("TETHER_SIM_DEBUG")) NSLog(@"[tether-sim] could not ask the reader for %@: %@", message[@"kind"], error);
        return NO;
    }
    _sequence += 1;
    uint32_t header[2] = {CFSwapInt32HostToLittle((uint32_t)body.length), CFSwapInt32HostToLittle(_sequence)};
    NSMutableData *packet = [NSMutableData dataWithBytes:header length:sizeof header];
    [packet appendData:body];
    const uint8_t *bytes = packet.bytes;
    NSUInteger left = packet.length;
    while (left > 0) {
        ssize_t done = write(_input, bytes, left);
        if (done > 0) {
            bytes += done;
            left -= (NSUInteger)done;
        } else if (done < 0 && errno == EAGAIN) {
            if (!TSBAXWaitFor(_input, POLLOUT, deadline)) {
                _closed = YES;  // Half a message was sent: nothing after it can be understood.
                return NO;
            }
        } else if (done == 0 || errno != EINTR) {
            _closed = YES;
            return NO;
        }
    }
    return YES;
}

/// The next whole message, or nil when none arrived in time or the reader ended.
- (NSData *)nextMessage:(uint32_t *)sequence deadline:(dispatch_time_t)deadline {
    while (true) {
        uint32_t header[2];
        if (_received.length >= sizeof header) {
            [_received getBytes:header length:sizeof header];
            uint32_t length = CFSwapInt32LittleToHost(header[0]);
            if (length > TSBAXReaderLargestMessage) {
                _closed = YES;
                return nil;
            }
            if (_received.length >= sizeof header + length) {
                *sequence = CFSwapInt32LittleToHost(header[1]);
                NSData *body = [_received subdataWithRange:NSMakeRange(sizeof header, length)];
                [_received replaceBytesInRange:NSMakeRange(0, sizeof header + length) withBytes:NULL length:0];
                return body;
            }
        }
        uint8_t bytes[65536];
        ssize_t count = read(_output, bytes, sizeof bytes);
        if (count > 0) {
            [_received appendBytes:bytes length:(NSUInteger)count];
        } else if (count == 0 || (errno != EAGAIN && errno != EINTR)) {
            _closed = YES;
            return nil;
        } else if (errno == EAGAIN && !TSBAXWaitFor(_output, POLLIN, deadline)) {
            return nil;
        }
    }
}

- (NSDictionary *)exchange:(NSDictionary *)message deadline:(dispatch_time_t)deadline {
    if (_closed) return nil;
    CFAbsoluteTime asked = CFAbsoluteTimeGetCurrent();
    deadline = MIN(deadline, dispatch_time(DISPATCH_TIME_NOW, (int64_t)(TSBAXReaderPatience * NSEC_PER_SEC)));
    if (![self sendMessage:message deadline:deadline]) return nil;
    uint32_t sequence = 0;
    NSData *body;
    do {
        body = [self nextMessage:&sequence deadline:deadline];
        if (!body) return nil;
        _answered = sequence;
    } while (sequence != _sequence);
    NSError *error = nil;
    NSDictionary *answer = [NSKeyedUnarchiver unarchivedObjectOfClasses:self.classes fromData:body error:&error];
    if (!answer && getenv("TETHER_SIM_DEBUG")) NSLog(@"[tether-sim] the reader's answer (%lu bytes) could not be read: %@", (unsigned long)body.length, error);
    if (getenv("TETHER_SIM_DEBUG")) {
        NSLog(@"[tether-sim] reader: %@ of %lu in %.1f ms, %lu bytes", message[@"kind"], (unsigned long)[message[@"points"] ?: answer[@"elements"] count],
              (CFAbsoluteTimeGetCurrent() - asked) * 1000, (unsigned long)body.length);
    }
    return [answer isKindOfClass:NSDictionary.class] ? answer : nil;
}

- (NSSet<Class> *)classes {
    if (_classes) return _classes;
    NSMutableSet<Class> *classes = [NSMutableSet setWithObjects:NSDictionary.class, NSArray.class, NSString.class, NSNumber.class, NSValue.class, NSAttributedString.class, NSData.class, NSNull.class, nil];
    for (NSString *name in @[ @"AXPTranslatorResponse", @"AXPTranslationObject", @"AXPiOSElementData" ]) {
        Class type = NSClassFromString(name);
        if (!type) continue;
        [classes addObject:type];
        if (![type respondsToSelector:@selector(allowedDecodableClasses)]) continue;
        for (Class allowed in [(id<TSBAXPDecodable>)type allowedDecodableClasses]) [classes addObject:allowed];
    }
    return _classes = classes;
}

- (BOOL)waitUntilReady:(NSTimeInterval)timeout {
    uint32_t sequence = 1;
    return [self nextMessage:&sequence deadline:dispatch_time(DISPATCH_TIME_NOW, (int64_t)(timeout * NSEC_PER_SEC))] && sequence == 0;
}

// MARK: One read

- (BOOL)beginRead {
    [self endRead];
    // An answer that came too late for an earlier read must be taken off the pipe before the
    // next question. While it is still missing the simulator is busy with it.
    uint32_t sequence = 0;
    while (!_closed && _answered != _sequence) {
        if (![self nextMessage:&sequence deadline:DISPATCH_TIME_NOW]) return NO;
        _answered = sequence;
    }
    if (_closed) return NO;
    _attributes = [NSMapTable strongToStrongObjectsMapTable];
    _hits = [NSMutableDictionary dictionary];
    return YES;
}

- (void)endRead {
    _front = nil;
    _attributes = nil;
    _hits = nil;
}

- (BOOL)keepElements:(NSArray *)elements answers:(NSArray *)answers attributes:(NSArray<NSNumber *> *)attributes {
    if (![elements isKindOfClass:NSArray.class] || ![answers isKindOfClass:NSArray.class] || answers.count != elements.count * attributes.count) return NO;
    [elements enumerateObjectsUsingBlock:^(id element, NSUInteger index, BOOL *stop) {
        NSMutableDictionary<NSNumber *, id> *known = [self->_attributes objectForKey:element];
        if (!known) {
            known = [NSMutableDictionary dictionary];
            [self->_attributes setObject:known forKey:element];
        }
        [attributes enumerateObjectsUsingBlock:^(NSNumber *attribute, NSUInteger column, BOOL *stopColumn) {
            known[attribute] = answers[index * attributes.count + column];
        }];
    }];
    return YES;
}

- (BOOL)fetchTreeOfDisplay:(unsigned int)displayID maxElements:(NSUInteger)maxElements maxDepth:(NSUInteger)maxDepth deadline:(dispatch_time_t)deadline {
    NSArray<NSNumber *> *attributes = [TSBAXPNodeAttributes() arrayByAddingObject:@(TSBAXPAttributeChildren)];
    NSDictionary *answer = [self exchange:@{ @"kind": @"tree", @"display": @(displayID), @"attributes": attributes, @"maxElements": @(maxElements), @"maxDepth": @(maxDepth) }
                                 deadline:deadline];
    if (![self keepElements:answer[@"elements"] answers:answer[@"answers"] attributes:attributes]) return NO;
    _front = answer[@"front"];
    return YES;
}

- (BOOL)fetchHitsAt:(NSArray<NSValue *> *)points display:(unsigned int)displayID deadline:(dispatch_time_t)deadline {
    if (points.count == 0) return YES;
    NSArray<NSNumber *> *attributes = [TSBAXPNodeAttributes() arrayByAddingObject:@(TSBAXPAttributeContext)];
    NSDictionary *answer = [self exchange:@{ @"kind": @"hits", @"display": @(displayID), @"attributes": attributes, @"points": points } deadline:deadline];
    NSArray *hits = answer[@"hits"];
    if (![hits isKindOfClass:NSArray.class] || hits.count != points.count) return NO;
    if (![self keepElements:answer[@"elements"] answers:answer[@"answers"] attributes:attributes]) return NO;
    [points enumerateObjectsUsingBlock:^(NSValue *point, NSUInteger index, BOOL *stop) { self->_hits[point] = hits[index]; }];
    return YES;
}

/// The elements found at points whose hit tests were fetched before, or nil when one is missing.
- (NSArray *)elementsAt:(NSArray<NSValue *> *)points {
    NSMutableArray *elements = [NSMutableArray array];
    for (NSValue *point in points) {
        id response = _hits[point];
        id element = [response respondsToSelector:@selector(resultData)] ? [(id<TSBAXPTranslatorResponse>)response resultData] : nil;
        if (!element || ![_attributes objectForKey:element]) return nil;
        [elements addObject:element];
    }
    return elements;
}

static BOOL TSBAXAreFrames(id list) {
    if (![list isKindOfClass:NSArray.class]) return NO;
    for (id frame in list) {
        if (![frame isKindOfClass:NSValue.class] || strcmp([frame objCType], @encode(CGRect)) != 0) return NO;
    }
    return YES;
}

- (NSArray<NSArray<NSValue *> *> *)barsAt:(NSArray<NSValue *> *)points height:(CGFloat)height deadline:(dispatch_time_t)deadline {
    NSArray *elements = [self elementsAt:points];
    if (!elements) return nil;
    NSArray *bars = [self exchange:@{ @"kind": @"bars", @"elements": elements, @"height": @(height) } deadline:deadline][@"bars"];
    if (![bars isKindOfClass:NSArray.class] || bars.count != points.count) return nil;
    for (id frames in bars) {
        if (!TSBAXAreFrames(frames)) return nil;
    }
    return bars;
}

- (NSArray<NSValue *> *)pageLeavesAt:(NSArray<NSValue *> *)points area:(CGRect)area seconds:(NSTimeInterval)seconds known:(NSArray<NSNumber *> **)known deadline:(dispatch_time_t)deadline {
    NSArray *elements = [self elementsAt:points];
    if (!elements) return nil;
    NSDictionary *answer = [self exchange:@{ @"kind": @"pages", @"elements": elements, @"area": [NSValue valueWithRect:area], @"seconds": @(seconds) } deadline:deadline];
    NSArray *met = answer[@"known"];
    if (!TSBAXAreFrames(answer[@"leaves"]) || ![met isKindOfClass:NSArray.class] || met.count != points.count) return nil;
    *known = met;
    return answer[@"leaves"];
}

- (id)answerRequest:(id)request display:(unsigned int)displayID deadline:(dispatch_time_t)deadline {
    id<TSBAXPTranslatorRequest> asked = request;
    id answer = nil;
    switch (asked.requestType) {
        case TSBAXPRequestFrontmostApplication:
            // Asking again means the first answer named no application.
            answer = _front;
            _front = nil;
            break;
        case TSBAXPRequestAttribute:
            answer = [_attributes objectForKey:asked.translation][@(asked.attributeType)];
            break;
        case TSBAXPRequestHitTest: {
            id point = asked.parameters[@"point"];
            if (![point isKindOfClass:NSValue.class]) break;
            if (!_hits[point] && ![self fetchHitsAt:@[ point ] display:displayID deadline:deadline]) return nil;
            answer = _hits[point];
            break;
        }
        default: break;
    }
    if (!answer) {
        if (getenv("TETHER_SIM_DEBUG")) NSLog(@"[tether-sim] reader asked for request %lu, attribute %lu alone", (unsigned long)asked.requestType, (unsigned long)asked.attributeType);
        answer = [self exchange:@{ @"kind": @"request", @"request": request } deadline:deadline][@"answer"];
    }
    return answer;
}

@end
