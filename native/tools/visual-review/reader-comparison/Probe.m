// Test-only observation of the real AppKit viewport and copy destination.
#import <AppKit/AppKit.h>
#import <objc/runtime.h>

static NSPasteboard *board;
static id activity;
static NSPasteboard *testBoard(id receiver, SEL selector) { return board; }
static void onMain(dispatch_block_t block) {
    if (NSThread.isMainThread) block();
    else dispatch_sync(dispatch_get_main_queue(), block);
}
static NSTextView *findReader(NSView *view) {
    if ([view isKindOfClass:NSTextView.class] &&
        [view.accessibilityLabel isEqualToString:@"Retained log text"]) return (NSTextView *)view;
    for (NSView *child in view.subviews) {
        NSTextView *found = findReader(child);
        if (found) return found;
    }
    return nil;
}
static NSTextView *reader(void) {
    for (NSWindow *window in NSApp.windows) {
        NSTextView *found = findReader(window.contentView);
        if (found) return found;
    }
    return nil;
}
// AppKit normally supplies these read-only parameters when VoiceOver moves its rotor.
@interface KSRotorQuery : NSObject
@property(copy) NSString *filterString;
@property(strong) NSAccessibilityCustomRotorItemResult *currentItem;
@property NSInteger searchDirection;
@end
@implementation KSRotorQuery
@end
@interface KSReaderProbe : NSObject
@end
@implementation KSReaderProbe
+ (void)initializeBoard {
    onMain(^{
        activity = [NSProcessInfo.processInfo beginActivityWithOptions:NSActivityUserInitiatedAllowingIdleSystemSleep reason:@"Testing the synthetic reader window"];
        board = [NSPasteboard pasteboardWithUniqueName];
        Method method = class_getClassMethod(NSPasteboard.class, @selector(generalPasteboard));
        method_setImplementation(method, (IMP)testBoard);
    });
}
+ (void)scrollToCharacter:(NSUInteger)index inset:(double)inset {
    onMain(^{
        NSTextView *v = reader();
        if (!v || index >= v.string.length) abort();
        NSLayoutManager *lm = v.layoutManager;
        [lm ensureLayoutForTextContainer:v.textContainer];
        NSUInteger glyph = [lm glyphIndexForCharacterAtIndex:index];
        NSRect line = [lm lineFragmentRectForGlyphAtIndex:glyph effectiveRange:NULL];
        NSScrollView *scroll = v.enclosingScrollView;
        [scroll.contentView scrollToPoint:NSMakePoint(0, NSMinY(line) + v.textContainerOrigin.y + inset)];
        [scroll reflectScrolledClipView:scroll.contentView];
    });
}
+ (NSUInteger)topCharacter {
    __block NSUInteger result = NSNotFound;
    onMain(^{
        NSTextView *v = reader();
        if (!v) abort();
        NSPoint top = NSMakePoint(0, MAX(0, NSMinY(v.visibleRect) - v.textContainerOrigin.y));
        NSLayoutManager *lm = v.layoutManager;
        NSUInteger glyph = [lm glyphIndexForPoint:top inTextContainer:v.textContainer];
        NSRange range;
        [lm lineFragmentRectForGlyphAtIndex:glyph effectiveRange:&range];
        result = [lm characterIndexForGlyphAtIndex:range.location];
    });
    return result;
}
static NSWindow *probeWindow(void) {
    for (NSWindow *w in NSApp.windows)
        if ([w.title isEqualToString:@"Kithscope synthetic reader comparison"]) return w;
    abort();
}
+ (void)showWindow { onMain(^{ NSWindow *w = probeWindow(); [w orderFrontRegardless]; if (!w.visible) abort(); }); }
static NSEvent *mouseEvent(NSWindow *w, NSEventType kind, NSPoint point) {
    return [NSEvent mouseEventWithType:kind location:point modifierFlags:0
        timestamp:NSProcessInfo.processInfo.systemUptime windowNumber:w.windowNumber
        context:nil eventNumber:0 clickCount:1 pressure:1];
}
static void postMouse(NSWindow *w, NSEventType kind, NSPoint point) {
    [NSApp postEvent:mouseEvent(w, kind, point) atStart:NO];
}
static void drag(NSWindow *w, NSPoint a, NSPoint b) {
    // Route the gesture to the view AppKit hit-tests in this background
    // fixture window. Window activation must never consume its first click.
    NSView *root = w.contentView;
    NSView *target = [root hitTest:[root.superview convertPoint:a fromView:nil]];
    if (!target) abort();
    [target mouseDown:mouseEvent(w, NSEventTypeLeftMouseDown, a)];
    dispatch_after(dispatch_time(DISPATCH_TIME_NOW, 50*NSEC_PER_MSEC), dispatch_get_main_queue(), ^{
        [target mouseDragged:mouseEvent(w, NSEventTypeLeftMouseDragged, NSMakePoint((a.x+b.x)/2,(a.y+b.y)/2))];
    });
    dispatch_after(dispatch_time(DISPATCH_TIME_NOW, 100*NSEC_PER_MSEC), dispatch_get_main_queue(), ^{
        [target mouseDragged:mouseEvent(w, NSEventTypeLeftMouseDragged, b)];
        [target mouseUp:mouseEvent(w, NSEventTypeLeftMouseUp, b)];
    });
}
static NSPoint glyphPoint(NSTextView *v, NSUInteger index) {
    NSRange glyphs = [v.layoutManager glyphRangeForCharacterRange:NSMakeRange(index,1) actualCharacterRange:NULL];
    NSRect rect = [v.layoutManager boundingRectForGlyphRange:glyphs inTextContainer:v.textContainer];
    NSPoint origin = v.textContainerOrigin;
    return [v convertPoint:NSMakePoint(NSMinX(rect)+origin.x+0.2,NSMidY(rect)+origin.y) toView:nil];
}
+ (void)dragFromCharacter:(NSUInteger)start to:(NSUInteger)end {
    onMain(^{
        NSTextView *v = reader();
        if (!v || end >= v.string.length) abort();
        NSWindow *w = v.window;
        [w makeFirstResponder:v];
        NSPoint a = glyphPoint(v,start), b = glyphPoint(v,end);
        postMouse(w, NSEventTypeLeftMouseDragged, b);
        postMouse(w, NSEventTypeLeftMouseUp, b);
        [v mouseDown:mouseEvent(w, NSEventTypeLeftMouseDown, a)];
    });
}
+ (void)dragFromX:(double)x y:(double)y toX:(double)xx y:(double)yy {
    onMain(^{
        NSWindow *w = probeWindow();
        double h = NSHeight(w.contentView.bounds);
        drag(w, NSMakePoint(x,h-y), NSMakePoint(xx,h-yy));
    });
}
static BOOL hasRotor(NSView *v) {
    if ([v.accessibilityLabel isEqualToString:@"Retained log reader"]) {
        for (NSAccessibilityCustomRotor *r in v.accessibilityCustomRotors)
            if ([r.label isEqualToString:@"Pod changes"]) {
                KSRotorQuery *q=[KSRotorQuery new];
                q.searchDirection=NSAccessibilityCustomRotorSearchDirectionNext;
                q.filterString=@"started";
                NSAccessibilityCustomRotorItemResult *hit=[r.itemSearchDelegate rotor:r resultForSearchParameters:(id)q];
                if (![hit.customLabel isEqualToString:@"synthetic-pod started"]) return NO;
                q.currentItem=hit;
                q.filterString=@"";
                hit=[r.itemSearchDelegate rotor:r resultForSearchParameters:(id)q];
                if (![hit.customLabel isEqualToString:@"other-pod resumed"]) return NO;
                q.currentItem=hit;
                q.searchDirection=NSAccessibilityCustomRotorSearchDirectionPrevious;
                hit=[r.itemSearchDelegate rotor:r resultForSearchParameters:(id)q];
                return [hit.customLabel isEqualToString:@"synthetic-pod started"];
            }
    }
    for (NSView *child in v.subviews) if (hasRotor(child)) return YES;
    return NO;
}
+ (void)savePanel {
    NSString *path=NSProcessInfo.processInfo.environment[@"KITHSCOPE_READER_CAPTURE"];
    if (!path) return;
    onMain(^{
        NSView *v=probeWindow().contentView;
        NSBitmapImageRep *rep=[v bitmapImageRepForCachingDisplayInRect:v.bounds];
        [v cacheDisplayInRect:v.bounds toBitmapImageRep:rep];
        [[rep representationUsingType:NSBitmapImageFileTypePNG properties:@{}] writeToFile:path atomically:YES];
    });
}
+ (BOOL)hasPodRotor {
    __block BOOL found=NO;
    onMain(^{ found=hasRotor(probeWindow().contentView); });
    return found;
}
+ (void)copyNativeSelection {
    onMain(^{ [reader() copy:nil]; });
}
+ (void)copyShortcut {
    onMain(^{
        NSWindow *w = probeWindow();
        for (NSNumber *kind in @[@(NSEventTypeKeyDown), @(NSEventTypeKeyUp)]) {
            NSEvent *event = [NSEvent keyEventWithType:kind.unsignedIntegerValue
                location:NSZeroPoint modifierFlags:NSEventModifierFlagCommand
                timestamp:NSProcessInfo.processInfo.systemUptime windowNumber:w.windowNumber
                context:nil characters:@"c" charactersIgnoringModifiers:@"c" isARepeat:NO keyCode:8];
            [NSApp postEvent:event atStart:NO];
        }
    });
}
+ (void)clearBoard { onMain(^{ [board clearContents]; }); }
+ (BOOL)copied:(NSString *)expected {
    __block BOOL exact = NO;
    onMain(^{
        NSData *actual = [[board stringForType:NSPasteboardTypeString] dataUsingEncoding:NSUTF8StringEncoding];
        exact = [actual isEqualToData:[expected dataUsingEncoding:NSUTF8StringEncoding]];
    });
    return exact;
}
+ (void)releaseBoard { onMain(^{ [board releaseGlobally]; [NSProcessInfo.processInfo endActivity:activity]; }); }
@end
