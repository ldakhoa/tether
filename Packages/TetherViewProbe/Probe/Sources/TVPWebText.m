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
     "const before = field.value, start = field.selectionStart, end = field.selectionEnd;"
     "const inserted = text.replace(/\\r\\n?/g, '\\n');"
     "if (field instanceof HTMLInputElement && inserted.includes('\\n')) return 'refused';"
     "const expected = start === null ? null : before.slice(0, start) + inserted + before.slice(end);"
     "if (expected !== null && field.maxLength >= 0 && expected.length > field.maxLength) return 'refused';"
     "const event = new InputEvent('beforeinput', {bubbles:true, composed:true, cancelable:true, inputType:'insertText', data:text});"
     "const allowed = field.dispatchEvent(event);"
     "if (!focused() || field.value !== before || field.selectionStart !== start || field.selectionEnd !== end) return 'unknown';"
     "if (!allowed || field.readOnly || field.matches(':disabled')) return 'refused';"
     "if (Date.now() > deadline || !document.execCommand('insertText', false, text)) return 'unknown';"
     "await new Promise(resolve => setTimeout(resolve, 32));"
     "if (!focused()) return 'unknown';"
     "if (field.value === before) return expected === before && field.selectionStart === field.selectionEnd ? 'identical' : 'unchanged';"
     "return (expected === null ? field.value.includes(inserted) : field.value === expected) ? 'changed' : 'unknown';";

BOOL TVPInsertWebText(UIView *responder, NSString *text, void (^finish)(NSString *status)) {
    UIView *view = responder;
    while (view && ![view isKindOfClass:WKWebView.class]) view = view.superview;
    if (!view) return NO;
    WKWebView *web = (WKWebView *)view;
    if (web.loading || !web.window.isKeyWindow || web.hidden || !responder.isFirstResponder || !web.URL ||
        ([responder conformsToProtocol:@protocol(UITextInput)] && ((id<UITextInput>)responder).markedTextRange)) {
        finish(@"unavailable");
        return YES;
    }
    NSDictionary *arguments = @{@"text": text, @"address": web.URL.absoluteString,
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
