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
     "const before = field.value, first = field.selectionStart, last = field.selectionEnd;"
     "const start = replace ? 0 : first, end = replace ? before.length : last;"
     "if (replace && before.length && first === null) return 'unsupported';"
     "const inserted = text.replace(/\\r\\n?/g, '\\n');"
     "if (field instanceof HTMLInputElement && inserted.includes('\\n')) return 'refused';"
     "const length = before.length - (end - start) + inserted.length;"
     "if (start !== null && field.maxLength >= 0 && length > field.maxLength) return 'refused';"
     "const identical = start !== null && end - start === inserted.length && before.startsWith(inserted, start);"
     "const event = new InputEvent('beforeinput', {bubbles:true, composed:true, cancelable:true, inputType:'insertText', data:text});"
     "const allowed = field.dispatchEvent(event);"
     "if (!focused() || field.value !== before || field.selectionStart !== first || field.selectionEnd !== last) return 'unknown';"
     "if (!allowed || field.readOnly || field.matches(':disabled')) return 'refused';"
     "if (replace && !before.length && !text) return 'identical';"
     "if (replace && before.length) {"
     "  field.setSelectionRange(0, before.length);"
     "  if (!focused() || field.value !== before || field.selectionStart !== 0 || field.selectionEnd !== before.length ||"
     "      field.readOnly || field.matches(':disabled')) return 'unknown';"
     "}"
     "if (Date.now() > deadline || !document.execCommand(text ? 'insertText' : 'delete', false, text)) return 'unknown';"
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

BOOL TVPInsertWebText(UIView *responder, NSString *text, BOOL replace, void (^finish)(NSString *status)) {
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
                                @"deadline": @(NSDate.date.timeIntervalSince1970 * 1000 + 1000)};
    [web callAsyncJavaScript:TVPWebEdit arguments:arguments inFrame:nil
              inContentWorld:[WKContentWorld worldWithName:@"dev.tether.typing"]
           completionHandler:^(id result, NSError *error) {
        if (error || ![result isKindOfClass:NSString.class] ||
            ![@[@"changed", @"identical", @"unchanged", @"unavailable", @"refused", @"unsupported"] containsObject:result]) {
            finish(@"unknown");
            return;
        }
        finish(result);
    }];
    return YES;
}
