import Foundation
import TetherCore

/// Answers accessibility requests from inside the simulator, many at a time.
///
/// Reading a screen takes several hundred small requests: one per attribute of each element and one
/// per hit test. From the Mac each is a round trip through CoreSimulator. This program runs in the
/// simulator next to the app, puts the same requests to the same translator there and sends the
/// answers back together. It keeps nothing between requests and never touches the app.
///
/// It speaks over stdin and stdout, so it ends with the process that started it, and also after
/// `idleSeconds` without a request. See `TSBAXReader` for the other side.
enum SimulatorAccessibilityHelper: NetworkRouteBinary {
    static let fileName = "TetherAccessibilityReader"
    static let cacheDirectory = Tether.applicationSupportDirectory.appending(path: "SimulatorUtilities", directoryHint: .isDirectory)
    static let idleSeconds = 300
    static let compilerArguments = [
        "--sdk", "iphonesimulator", "clang", "-fobjc-arc", "-O2", "-Wall", "-Werror",
        "-arch", "arm64", "-arch", "x86_64", "-mios-simulator-version-min=17.0",
        "-framework", "Foundation", "-framework", "CoreGraphics",
    ]

    static let source = #"""
        #import <CoreGraphics/CoreGraphics.h>
        #import <Foundation/Foundation.h>
        #import <dlfcn.h>
        #import <poll.h>
        #import <stdatomic.h>
        #import <unistd.h>

        // Every message is a length, a sequence number (both 32 bits, little endian) and a keyed
        // archive of a dictionary. An answer repeats the sequence number of its request. The
        // program sends one message with the number 0 once it is ready.

        @protocol TranslatorClass
        + (id)sharediOSInstance;
        @end
        @protocol Translator
        - (id)processTranslatorRequest:(id)request;
        - (CFTypeRef)createPlatformElementFromTranslationObject:(id)translation;
        - (id)translationObjectFromPlatformElement:(CFTypeRef)element;
        @end
        @protocol Translation
        - (int)pid;
        @end
        @protocol ElementClass
        + (id)elementWithAXUIElement:(CFTypeRef)element;
        @end
        @protocol Element
        - (id<Element>)elementParent;
        - (NSArray *)children;
        - (id)uiElement;
        - (CFTypeRef)axElement;
        @end
        @protocol RequestClass
        + (id)requestWithTranslation:(id)translation;
        @end
        @protocol Request
        - (void)setRequestType:(NSUInteger)type;
        - (void)setAttributeType:(NSUInteger)type;
        - (void)setParameters:(NSDictionary *)parameters;
        @end
        @protocol Response
        - (id)resultData;
        - (void)setResultData:(id)data;
        - (void)setAssociatedRequestType:(NSUInteger)type;
        @end

        enum { RequestAttribute = 2, RequestFrontmostApplication = 4, RequestHitTest = 6, AttributeChildren = 8, AttributeFrame = 21 };

        static id<Translator> translator;
        static Class requestClass, responseClass, translationClass, elementClass;  // elementClass: AXElement
        static BOOL findsParents;

        static CFTypeRef (*createSystemWideElement)(void);
        static int (*copyElementAtPosition)(CFTypeRef, float, float, CFTypeRef *);
        static int (*setMessagingTimeout)(CFTypeRef, float);

        static id process(id request) {
            id response = nil;
            @try {
                response = [translator processTranslatorRequest:request];
            } @catch (NSException *exception) {
                response = nil;
            }
            return response ?: NSNull.null;
        }

        static id ask(id translation, NSUInteger type, NSUInteger attribute, NSDictionary *parameters) {
            id request = [(Class<RequestClass>)requestClass requestWithTranslation:translation ?: [translationClass new]];
            [(id<Request>)request setRequestType:type];
            [(id<Request>)request setAttributeType:attribute];
            if (parameters) [(id<Request>)request setParameters:parameters];
            return process(request);
        }

        static id result(id response) {
            return response == NSNull.null ? nil : [(id<Response>)response resultData];
        }

        static void readAttributes(id element, NSArray<NSNumber *> *attributes, NSMutableArray *answers, NSArray *__strong *children) {
            for (NSNumber *attribute in attributes) {
                id answer = ask(element, RequestAttribute, attribute.unsignedIntegerValue, nil);
                [answers addObject:answer];
                if (children && attribute.unsignedIntegerValue == AttributeChildren) {
                    id list = result(answer);
                    *children = [list isKindOfClass:NSArray.class] ? list : nil;
                }
            }
        }

        /// The frontmost application and every element below it, parents before their children.
        static NSDictionary *readTree(NSDictionary *message) {
            NSArray<NSNumber *> *attributes = message[@"attributes"];
            NSUInteger maxElements = [message[@"maxElements"] unsignedIntegerValue], maxDepth = [message[@"maxDepth"] unsignedIntegerValue];
            id front = ask(nil, RequestFrontmostApplication, 0, @{ @"displayId": message[@"display"] });
            NSMutableArray *elements = [NSMutableArray array], *depths = [NSMutableArray array], *answers = [NSMutableArray array];
            id application = result(front);
            if ([application isKindOfClass:translationClass]) {
                [elements addObject:application];
                [depths addObject:@0];
            }
            for (NSUInteger index = 0; index < elements.count; index++) {
                @autoreleasepool {
                    NSArray *children = nil;
                    readAttributes(elements[index], attributes, answers, &children);
                    NSUInteger depth = [depths[index] unsignedIntegerValue];
                    if (depth >= maxDepth) continue;
                    for (id child in children) {
                        if (elements.count >= maxElements) break;
                        if (![child isKindOfClass:translationClass]) continue;
                        [elements addObject:child];
                        [depths addObject:@(depth + 1)];
                    }
                }
            }
            return @{ @"front": front, @"elements": elements, @"answers": answers };
        }

        /// The answer to a hit test at each point. An app answers one question at a time, but the way
        /// to it and back takes longer than that, so several are kept on the way. Few points are
        /// done sooner one after another.
        static NSArray *hitTestAll(NSArray<NSValue *> *points, NSNumber *display) {
            size_t count = points.count;
            CFTypeRef *found = calloc(MAX(count, 1), sizeof *found);
            if (found && count >= 40 && display.unsignedIntValue == 0 && responseClass && createSystemWideElement && copyElementAtPosition && setMessagingTimeout) {
                atomic_size_t taken = 0, *next = &taken;
                dispatch_apply(4, dispatch_get_global_queue(QOS_CLASS_USER_INITIATED, 0), ^(size_t worker) {
                    CFTypeRef screen = createSystemWideElement();
                    if (!screen) return;
                    setMessagingTimeout(screen, 2);
                    for (size_t index; (index = atomic_fetch_add(next, 1)) < count;) {
                        CGPoint point = CGPointZero;
                        [points[index] getValue:&point size:sizeof point];
                        if (copyElementAtPosition(screen, point.x, point.y, &found[index]) != 0) found[index] = NULL;
                    }
                    CFRelease(screen);
                });
            }
            NSMutableArray *answers = [NSMutableArray arrayWithCapacity:count];
            for (size_t index = 0; index < count; index++) {
                id element = found && found[index] ? [translator translationObjectFromPlatformElement:found[index]] : nil;
                if (found && found[index]) CFRelease(found[index]);
                if (!element) {
                    [answers addObject:ask(nil, RequestHitTest, 0, @{ @"displayId": display, @"point": points[index] })];
                    continue;
                }
                id<Response> response = [responseClass new];
                [response setAssociatedRequestType:RequestHitTest];
                [response setResultData:element];
                [answers addObject:response];
            }
            free(found);
            return answers;
        }

        /// What each point answers with, and the attributes of each element found, once.
        static NSDictionary *hitTest(NSDictionary *message) {
            NSArray<NSNumber *> *attributes = message[@"attributes"];
            NSMutableArray *elements = [NSMutableArray array], *answers = [NSMutableArray array];
            NSMutableSet *known = [NSMutableSet set];
            NSArray *hits = hitTestAll(message[@"points"], message[@"display"]);
            for (id hit in hits) {
                @autoreleasepool {
                    id element = result(hit);
                    if (![element isKindOfClass:translationClass] || [known containsObject:element]) continue;
                    [known addObject:element];
                    [elements addObject:element];
                    readAttributes(element, attributes, answers, NULL);
                }
            }
            return @{ @"hits": hits, @"elements": elements, @"answers": answers };
        }

        static CGRect frameOf(id translation) {
            if (!translation) return CGRectNull;
            id value = result(ask(translation, RequestAttribute, AttributeFrame, nil));
            CGRect frame = CGRectNull;
            if ([value isKindOfClass:NSValue.class] && strcmp([value objCType], @encode(CGRect)) == 0) [value getValue:&frame size:sizeof frame];
            return frame;
        }

        static id translationOf(id<Element> element) {
            id part = [element uiElement];
            CFTypeRef reference = [part respondsToSelector:@selector(axElement)] ? [part axElement] : NULL;
            return reference ? [translator translationObjectFromPlatformElement:reference] : nil;
        }

        /// The outermost element of the same process around `translation`. With a `height`, the
        /// outermost that still ends above it, or nil when the element itself does not.
        static id<Element> outermost(id translation, CGFloat height) {
            CFTypeRef platform = [translator createPlatformElementFromTranslationObject:translation];
            if (!platform) return nil;
            id<Element> element = [(Class<ElementClass>)elementClass elementWithAXUIElement:platform], found = nil;
            CFRelease(platform);
            for (int step = 0; element && step < 100; step++) {
                id around = translationOf(element);
                if (!around || [around pid] != [translation pid]) break;
                if (height > 0) {
                    CGRect frame = frameOf(around);
                    if (CGRectIsNull(frame) || CGRectGetMinY(frame) < -0.5 || CGRectGetMaxY(frame) > height) break;
                }
                found = element;
                element = [element elementParent];
            }
            return found;
        }

        /// Everything an element holds. The translator's own list leaves out most of what a web page
        /// or the status bar has.
        static NSArray *childrenOf(id<Element> element) {
            NSArray *children = [element children];
            return [children isKindOfClass:NSArray.class] ? children : @[];
        }

        static NSValue *boxed(CGRect frame) {
            return [NSValue valueWithBytes:&frame objCType:@encode(CGRect)];
        }

        /// For each element, the frames of the bar it is part of and of everything in that bar.
        static NSDictionary *readBars(NSDictionary *message) {
            NSMutableArray *bars = [NSMutableArray array];
            NSMutableArray<NSSet *> *known = [NSMutableArray array];
            NSMutableArray<NSArray *> *knownFrames = [NSMutableArray array];
            CGFloat height = [message[@"height"] doubleValue];
            for (id element in message[@"elements"]) {
                @autoreleasepool {
                    NSUInteger index = [known indexOfObjectPassingTest:^BOOL(NSSet *parts, NSUInteger position, BOOL *stop) { return [parts containsObject:element]; }];
                    if (index != NSNotFound) {
                        [bars addObject:knownFrames[index]];
                        continue;
                    }
                    NSMutableArray *parts = [NSMutableArray arrayWithObjects:outermost(element, height), nil], *frames = [NSMutableArray array];
                    NSMutableSet *met = [NSMutableSet set];
                    for (NSUInteger next = 0; next < parts.count && parts.count <= 100; next++) {
                        id part = translationOf(parts[next]);
                        if (part) [met addObject:part];
                        [frames addObject:boxed(frameOf(part))];
                        [parts addObjectsFromArray:childrenOf(parts[next])];
                    }
                    // Nothing that looks like a bar, or too much for one, has to be searched.
                    if (![met containsObject:element] || frames.count != parts.count) {
                        [bars addObject:@[]];
                        continue;
                    }
                    [bars addObject:frames];
                    [known addObject:met];
                    [knownFrames addObject:frames];
                }
            }
            return @{ @"bars": bars };
        }

        /// The frames of everything without children that the processes of these elements show in
        /// `area`, in document order, and which of the elements were met on the way. Nothing at
        /// all when that takes too long.
        static NSDictionary *readPages(NSDictionary *message) {
            NSArray *elements = message[@"elements"];
            CGRect area = CGRectNull;
            [message[@"area"] getValue:&area size:sizeof area];
            CFAbsoluteTime stop = CFAbsoluteTimeGetCurrent() + [message[@"seconds"] doubleValue];
            NSMutableArray *leaves = [NSMutableArray array];
            NSMutableSet *met = [NSMutableSet set], *processes = [NSMutableSet set];
            for (id element in elements) {
                if ([processes containsObject:@([element pid])]) continue;
                [processes addObject:@([element pid])];
                NSMutableArray *left = [NSMutableArray arrayWithObjects:outermost(element, 0), nil];
                while (left.count > 0) {
                    @autoreleasepool {
                        if (CFAbsoluteTimeGetCurrent() > stop) return @{};
                        id<Element> next = left.lastObject;
                        [left removeLastObject];
                        id translation = translationOf(next);
                        if (!translation || [met containsObject:translation]) continue;
                        CGRect frame = frameOf(translation);
                        // What is in an element off screen is off screen too. One without an area
                        // can still hold something that has one.
                        BOOL empty = CGRectIsNull(frame) || CGRectIsEmpty(frame);
                        if (!empty && !CGRectIntersectsRect(frame, area)) continue;
                        [met addObject:translation];
                        NSArray *children = childrenOf(next);
                        if (children.count == 0 && !empty) [leaves addObject:boxed(frame)];
                        [left addObjectsFromArray:children.reverseObjectEnumerator.allObjects];
                    }
                }
            }
            NSMutableArray *known = [NSMutableArray array];
            for (id element in elements) [known addObject:@([met containsObject:element])];
            return @{ @"leaves": leaves, @"known": known };
        }

        static BOOL transfer(int descriptor, uint8_t *bytes, size_t count, BOOL writing) {
            while (count > 0) {
                ssize_t done = writing ? write(descriptor, bytes, count) : read(descriptor, bytes, count);
                if (done < 0 && errno == EINTR) continue;
                if (done <= 0) return NO;
                bytes += done;
                count -= (size_t)done;
            }
            return YES;
        }

        static BOOL reply(uint32_t sequence, NSDictionary *message) {
            NSData *body = [NSKeyedArchiver archivedDataWithRootObject:message requiringSecureCoding:YES error:NULL] ?: [NSData data];
            uint32_t header[2] = { CFSwapInt32HostToLittle((uint32_t)body.length), CFSwapInt32HostToLittle(sequence) };
            return transfer(STDOUT_FILENO, (uint8_t *)header, sizeof header, YES) && transfer(STDOUT_FILENO, (uint8_t *)body.bytes, body.length, YES);
        }

        static void serve(int idleSeconds) {
            NSMutableSet *classes = [NSMutableSet setWithObjects:NSDictionary.class, NSArray.class, NSString.class, NSNumber.class, NSValue.class, NSAttributedString.class,
                                                                 NSData.class, NSNull.class, requestClass, translationClass, nil];
            for (Class type in @[ requestClass, translationClass ]) {
                if ([type respondsToSelector:@selector(allowedDecodableClasses)]) {
                    id more = [type performSelector:@selector(allowedDecodableClasses)];
                    for (Class allowed in more) [classes addObject:allowed];
                }
            }
            // The app in front loads its accessibility support when it is first asked.
            (void)ask(nil, RequestFrontmostApplication, 0, @{ @"displayId": @0 });
            if (!reply(0, @{})) return;
            struct pollfd input = { .fd = STDIN_FILENO, .events = POLLIN };
            while (true) {
                @autoreleasepool {
                    int ready = poll(&input, 1, idleSeconds * 1000);
                    if (ready < 0 && errno == EINTR) continue;
                    if (ready <= 0) return;
                    uint32_t header[2];
                    if (!transfer(STDIN_FILENO, (uint8_t *)header, sizeof header, NO)) return;
                    uint32_t length = CFSwapInt32LittleToHost(header[0]);
                    if (length > 1 << 20) return;
                    NSMutableData *body = [NSMutableData dataWithLength:length];
                    if (!transfer(STDIN_FILENO, body.mutableBytes, length, NO)) return;
                    NSDictionary *message = [NSKeyedUnarchiver unarchivedObjectOfClasses:classes fromData:body error:NULL];
                    NSString *kind = [message isKindOfClass:NSDictionary.class] ? message[@"kind"] : nil;
                    NSDictionary *answer = @{};
                    if ([kind isEqual:@"tree"]) answer = readTree(message);
                    else if ([kind isEqual:@"hits"]) answer = hitTest(message);
                    else if (findsParents && [kind isEqual:@"bars"]) answer = readBars(message);
                    else if (findsParents && [kind isEqual:@"pages"]) answer = readPages(message);
                    else if ([kind isEqual:@"request"] && [message[@"request"] isKindOfClass:requestClass]) answer = @{ @"answer": process(message[@"request"]) };
                    if (!reply(CFSwapInt32LittleToHost(header[1]), answer)) return;
                }
            }
        }

        int main(int argc, const char **argv) {
            const char *udid = getenv("SIMULATOR_UDID");
            if (argc != 3 || !udid || strcasecmp(udid, argv[1]) != 0) {
                fprintf(stderr, "The accessibility reader must run inside the selected simulator.\n");
                return 1;
            }
            int idleSeconds = atoi(argv[2]);
            signal(SIGPIPE, SIG_IGN);
            dlopen("/System/Library/PrivateFrameworks/AccessibilityPlatformTranslation.framework/AccessibilityPlatformTranslation", RTLD_NOW);
            Class translatorClass = NSClassFromString(@"AXPTranslator");
            requestClass = NSClassFromString(@"AXPTranslatorRequest");
            translationClass = NSClassFromString(@"AXPTranslationObject");
            if (![translatorClass respondsToSelector:@selector(sharediOSInstance)] || ![requestClass respondsToSelector:@selector(requestWithTranslation:)] || !translationClass) {
                fprintf(stderr, "This simulator has no accessibility translator.\n");
                return 1;
            }
            translator = [(Class<TranslatorClass>)translatorClass sharediOSInstance];
            if (![(id)translator respondsToSelector:@selector(processTranslatorRequest:)]) {
                fprintf(stderr, "This simulator's accessibility translator takes no requests.\n");
                return 1;
            }
            Class answerClass = NSClassFromString(@"AXPTranslatorResponse");
            if ([answerClass instancesRespondToSelector:@selector(setResultData:)] && [answerClass instancesRespondToSelector:@selector(setAssociatedRequestType:)] &&
                [(id)translator respondsToSelector:@selector(translationObjectFromPlatformElement:)]) responseClass = answerClass;
            createSystemWideElement = dlsym(RTLD_DEFAULT, "AXUIElementCreateSystemWide");
            copyElementAtPosition = dlsym(RTLD_DEFAULT, "AXUIElementCopyElementAtPosition");
            setMessagingTimeout = dlsym(RTLD_DEFAULT, "AXUIElementSetMessagingTimeout");
            // Without a way to an element's parent everything is searched with hit tests.
            elementClass = NSClassFromString(@"AXElement");
            findsParents = [(id)translator respondsToSelector:@selector(createPlatformElementFromTranslationObject:)] &&
                [(id)translator respondsToSelector:@selector(translationObjectFromPlatformElement:)] &&
                [elementClass respondsToSelector:@selector(elementWithAXUIElement:)] &&
                [elementClass instancesRespondToSelector:@selector(elementParent)] && [elementClass instancesRespondToSelector:@selector(children)] &&
                [elementClass instancesRespondToSelector:@selector(uiElement)];
            // The translator refuses to set itself up on the main queue.
            dispatch_async(dispatch_queue_create("requests", DISPATCH_QUEUE_SERIAL), ^{
                serve(idleSeconds);
                exit(0);
            });
            dispatch_main();
        }
        """#
}
