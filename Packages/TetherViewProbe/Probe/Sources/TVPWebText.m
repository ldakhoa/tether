#import "TVPProbe.h"
#import <WebKit/WebKit.h>

static NSString *const TVPWebEdit =
    @"const field = document.activeElement;"
     "const focused = () => document.hasFocus() && field === document.activeElement && field.isConnected && location.href === address;"
     "if (Date.now() > deadline) return 'unavailable';"
     "if (!field || !focused()) return 'unavailable';"
     "if (!(field instanceof HTMLTextAreaElement) && !(field instanceof HTMLInputElement && "
     "['text', 'tel', 'search', 'url', 'email', 'password'].includes(field.type))) return 'unsupported';"
     "if (field.readOnly || field.matches(':disabled')) return 'refused';"
     // WKWebView can keep the same UIKit responder while moving between HTML inputs.
     // Keep the element in the isolated content world, without retaining a removed field.
     "if (prepare) {"
     "  globalThis.pendingReplacement = new WeakMap([[field, focus]]);"
     "  return 'ready';"
     "}"
     "if (focus) {"
     "  if (globalThis.pendingReplacement?.get(field) !== focus) return 'unavailable';"
     "  globalThis.pendingReplacement.delete(field);"
     "}"
     "const before = field.value, first = field.selectionStart, last = field.selectionEnd;"
     "const start = replace ? 0 : first, end = replace ? before.length : last;"
     "if (replace && before.length && first === null) return 'unsupported';"
     "const inserted = text.replace(/\\r\\n?/g, '\\n');"
     "if (field instanceof HTMLInputElement && inserted.includes('\\n')) return 'refused';"
     "const length = before.length - (end - start) + inserted.length;"
     "if (start !== null && field.maxLength >= 0 && length > field.maxLength) return 'refused';"
     "const identical = start !== null && end - start === inserted.length && before.startsWith(inserted, start);"
     "const direction = field.selectionDirection;"
     "const select = replace && before.length && (first !== start || last !== end);"
     "const ready = () => focused() && field.value === before && field.selectionStart === (select ? start : first) &&"
     "  field.selectionEnd === (select ? end : last);"
     "const deleting = replace && !text;"
     "const event = new InputEvent('beforeinput', {bubbles:true, composed:true, cancelable:true,"
     "  inputType:deleting ? 'deleteContentBackward' : 'insertText', data:deleting ? null : text});"
     "let sent = false;"
     "try {"
     "  if (select) field.setSelectionRange(start, end);"
     "  if (!ready()) return 'unknown';"
     "  const allowed = field.dispatchEvent(event);"
     "  if (!ready()) return 'unknown';"
     "  if (!allowed || field.readOnly || field.matches(':disabled')) return 'refused';"
     "  if (deleting && !before.length) return 'identical';"
     "  if (Date.now() > deadline) return 'unknown';"
     "  sent = document.execCommand(deleting ? 'delete' : 'insertText', false, text);"
     "  if (!sent) return 'unknown';"
     "} finally {"
     "  if (select && !sent && ready()) field.setSelectionRange(first, last, direction);"
     "}"
     "await new Promise(resolve => setTimeout(resolve, 32));"
     "if (!focused()) return 'unknown';"
     "const after = field.value;"
     "if (after === before) return identical && field.selectionStart === field.selectionEnd ? 'identical' : 'unchanged';"
     "if (start === null) return after.includes(inserted) ? 'changed' : 'unknown';"
     "if (after.length !== length || !after.startsWith(inserted, start)) return 'unknown';"
     "for (let index = 0; index < start; index++) if (before.charCodeAt(index) !== after.charCodeAt(index)) return 'unknown';"
     "for (let index = end; index < before.length; index++) "
     "if (before.charCodeAt(index) !== after.charCodeAt(index + length - before.length)) return 'unknown';"
     "return 'changed';";

BOOL TVPInsertWebText(UIView *responder, NSString *text, BOOL replace, NSString *focus,
                      BOOL prepare, void (^finish)(NSString *status)) {
    UIView *view = responder;
    while (view && ![view isKindOfClass:WKWebView.class]) view = view.superview;
    if (!view) return NO;
    WKWebView *web = (WKWebView *)view;
    if (web.loading || !web.window.isKeyWindow || web.hidden || !responder.isFirstResponder || !web.URL ||
        ([responder conformsToProtocol:@protocol(UITextInput)] && ((id<UITextInput>)responder).markedTextRange)) {
        finish(@"unavailable");
        return YES;
    }
    NSDictionary *arguments = @{@"text": text, @"replace": @(replace), @"address": web.URL.absoluteString,
                                @"focus": focus ?: @"", @"prepare": @(prepare),
                                @"deadline": @(NSDate.date.timeIntervalSince1970 * 1000 + 1000)};
    // Keep the isolated world alive between preparation and the edit. Looking it up
    // by name alone can yield a fresh world with no record of the checked field.
    static WKContentWorld *world;
    if (!world) world = [WKContentWorld worldWithName:@"dev.tether.typing"];
    [web callAsyncJavaScript:TVPWebEdit arguments:arguments inFrame:nil inContentWorld:world
           completionHandler:^(id result, NSError *error) {
        if (error || ![result isKindOfClass:NSString.class] ||
            ![@[@"changed", @"identical", @"unchanged", @"unavailable", @"refused", @"unsupported", @"ready"] containsObject:result]) {
            finish(@"unknown");
            return;
        }
        finish(result);
    }];
    return YES;
}
