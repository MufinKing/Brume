//! Small AppKit helpers shared by the interface code.
use block2::RcBlock;
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, NSObject, NSObjectProtocol, ProtocolObject};
use objc2::{AnyThread, DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::*;
use objc2_core_foundation::{CGFloat, CGPoint, CGRect, CGSize};
use objc2_core_graphics::{CGColor, CGPath};
use objc2_foundation::*;
use objc2_quartz_core::{CABasicAnimation, CALayer, CAMediaTiming, CAMediaTimingFunction, CATransaction, CATransition};
use std::cell::{Cell, RefCell};
use std::rc::Rc;

pub fn mtm() -> MainThreadMarker {
    MainThreadMarker::new().expect("interface code runs on the main thread")
}
pub fn ns(s: &str) -> Retained<NSString> {
    NSString::from_str(s)
}
pub fn rect(x: CGFloat, y: CGFloat, w: CGFloat, h: CGFloat) -> CGRect {
    CGRect::new(CGPoint::new(x, y), CGSize::new(w.max(0.0), h.max(0.0)))
}
pub fn url(s: &str) -> Option<Retained<NSURL>> {
    NSURL::URLWithString(&ns(s))
}
pub fn url_str(u: &NSURL) -> String {
    u.absoluteString().map(|s| s.to_string()).unwrap_or_default()
}

pub fn symbol(name: &str, size: CGFloat) -> Option<Retained<NSImage>> {
    let i = NSImage::imageWithSystemSymbolName_accessibilityDescription(&ns(name), None)?;
    let c = NSImageSymbolConfiguration::configurationWithPointSize_weight(size, unsafe { NSFontWeightMedium });
    i.imageWithSymbolConfiguration(&c)
}

pub fn white(w: CGFloat, a: CGFloat) -> Retained<NSColor> {
    NSColor::colorWithSRGBRed_green_blue_alpha(w, w, w, a)
}

/// Workspace colours: a start and an end for the window gradient.
pub const COLORS: [(&str, [f64; 3], [f64; 3]); 8] = [
    ("Mist", [0.55, 0.62, 0.72], [0.72, 0.70, 0.80]),
    ("Coral", [0.98, 0.52, 0.45], [0.98, 0.72, 0.50]),
    ("Honey", [0.96, 0.74, 0.32], [0.95, 0.86, 0.55]),
    ("Moss", [0.45, 0.72, 0.50], [0.68, 0.82, 0.55]),
    ("Lagoon", [0.30, 0.70, 0.74], [0.45, 0.80, 0.70]),
    ("Sky", [0.36, 0.58, 0.96], [0.50, 0.76, 0.98]),
    ("Iris", [0.56, 0.46, 0.94], [0.78, 0.58, 0.96]),
    ("Rose", [0.94, 0.44, 0.66], [0.98, 0.64, 0.72]),
];
/// Colours of the user's own share the number that names a preset: this bit, then 24 bits for the start and for the end.
const FREE: usize = 1 << 48;
pub fn free(a: [f64; 3], z: [f64; 3]) -> usize {
    let rgb = |c: [f64; 3]| c.iter().fold(0, |n, v| n << 8 | (v.clamp(0.0, 1.0) * 255.0).round() as usize);
    FREE | rgb(a) << 24 | rgb(z)
}
/// One colour of the user's own, with an end that goes with it.
pub fn free_one(a: [f64; 3]) -> usize {
    // Rounded first, so the same colour always gives the same end.
    let (a, _) = accent(free(a, a));
    free(a, a.map(|v| v + (1.0 - v) * 0.3))
}
pub fn accent(i: usize) -> ([f64; 3], [f64; 3]) {
    if i >= FREE {
        let rgb = |n: usize| [n >> 16, n >> 8, n].map(|v| (v & 255) as f64 / 255.0);
        return (rgb(i >> 24), rgb(i));
    }
    let c = COLORS[i % COLORS.len()];
    (c.1, c.2)
}
pub fn rgba(c: [f64; 3], a: f64) -> Retained<NSColor> {
    NSColor::colorWithSRGBRed_green_blue_alpha(c[0], c[1], c[2], a)
}

pub fn is_dark(v: &NSView) -> bool {
    v.effectiveAppearance().name().to_string().contains("Dark")
}
pub fn layer(v: &NSView) -> Retained<CALayer> {
    v.setWantsLayer(true);
    v.layer().expect("layer-backed view")
}
pub fn fill(v: &NSView, c: Option<&NSColor>) {
    let c = c.map(|c| c.CGColor());
    layer(v).setBackgroundColor(c.as_deref().map(|c: &CGColor| c));
}

pub fn font(size: CGFloat, bold: bool) -> Retained<NSFont> {
    if bold { NSFont::systemFontOfSize_weight(size, unsafe { NSFontWeightSemibold }) } else { NSFont::systemFontOfSize(size) }
}
pub fn label(size: CGFloat, bold: bool) -> Retained<NSTextField> {
    let l = NSTextField::labelWithString(&ns(""), mtm());
    l.setFont(Some(&font(size, bold)));
    l.setLineBreakMode(NSLineBreakMode::ByTruncatingTail);
    l.setUsesSingleLineMode(true);
    l
}

/// The solid, rounded background of floating panels. Text on see-through material was too faint.
pub fn panel(radius: CGFloat) -> Retained<NSVisualEffectView> {
    let v = NSVisualEffectView::new(mtm());
    v.setMaterial(NSVisualEffectMaterial::WindowBackground);
    v.setBlendingMode(NSVisualEffectBlendingMode::WithinWindow);
    v.setState(NSVisualEffectState::Active);
    layer(&v).setCornerRadius(radius);
    layer(&v).setMasksToBounds(true);
    v
}

/// Has VoiceOver speak something that only appears on screen.
pub fn announce(w: &NSWindow, t: &str) {
    unsafe {
        let d: Retained<NSDictionary<NSString, AnyObject>> = NSDictionary::from_retained_objects(&[NSAccessibilityAnnouncementKey], &[ns(t).into_super().into_super()]);
        NSAccessibilityPostNotificationWithUserInfo(w, NSAccessibilityAnnouncementRequestedNotification, Some(&d));
    }
}

thread_local! {
    /// Copy of the "Smooth animations" setting.
    pub static MOTION: Cell<bool> = const { Cell::new(false) };
}

pub fn reduce_motion() -> bool {
    !MOTION.get() && NSWorkspace::sharedWorkspace().accessibilityDisplayShouldReduceMotion()
}

/// Runs `f` inside an animation. `animator()` proxies and layer changes made in it are animated.
pub fn animate(secs: f64, f: impl Fn(), done: impl Fn() + 'static) {
    let secs = if reduce_motion() { 0.0 } else { secs };
    NSAnimationContext::beginGrouping();
    let ctx = NSAnimationContext::currentContext();
    ctx.setDuration(secs);
    ctx.setAllowsImplicitAnimation(true);
    ctx.setTimingFunction(Some(&CAMediaTimingFunction::functionWithControlPoints(0.32, 0.72, 0.0, 1.0)));
    let b = RcBlock::new(done);
    ctx.setCompletionHandler(Some(&b));
    f();
    NSAnimationContext::endGrouping();
}

/// Cross-fades whatever changes in `v` during this turn of the run loop.
pub fn fade(v: &NSView) {
    if !reduce_motion() {
        let t = CATransition::animation();
        t.setDuration(0.16);
        layer(v).addAnimation_forKey(&t, Some(&ns("fade")));
    }
}

/// Applies layer changes at once, without Core Animation's default fade.
pub fn instantly(f: impl FnOnce()) {
    CATransaction::begin();
    CATransaction::setDisableActions(true);
    f();
    CATransaction::commit();
}

pub fn set_frame(v: &NSView, r: CGRect, anim: bool) {
    if v.frame() == r {
        return;
    }
    if anim {
        let p: Retained<NSView> = unsafe { msg_send![v, animator] };
        p.setFrame(r);
    } else {
        v.setFrame(r);
    }
}
/// Applies view changes at once, even inside `animate`.
pub fn at_once(f: impl FnOnce()) {
    NSAnimationContext::beginGrouping();
    let ctx = NSAnimationContext::currentContext();
    ctx.setDuration(0.0);
    ctx.setAllowsImplicitAnimation(false);
    f();
    NSAnimationContext::endGrouping();
}
/// Tells Core Animation the outline of a shadow. Without it the shadow is worked out from
/// everything inside the view, again each time a page draws.
pub fn shadow_path(v: &NSView, s: CGSize, r: CGFloat, anim: bool) {
    let l = layer(v);
    let r = r.min(s.width / 2.0).min(s.height / 2.0).max(0.0);
    let new = unsafe { CGPath::with_rounded_rect(rect(0.0, 0.0, s.width, s.height), r, r, std::ptr::null()) };
    let old = l.shadowPath();
    if CGPath::equal_to_path(old.as_deref(), Some(&new)) {
        return;
    }
    let secs = NSAnimationContext::currentContext().duration();
    if let Some(old) = old.filter(|_| anim && secs > 0.0) {
        let a = CABasicAnimation::animationWithKeyPath(Some(&ns("shadowPath")));
        // Core Graphics paths are valid Objective-C objects.
        unsafe { a.setFromValue(Some(&*(&*old as *const CGPath as *const AnyObject))) };
        a.setDuration(secs);
        a.setTimingFunction(NSAnimationContext::currentContext().timingFunction().as_deref());
        l.addAnimation_forKey(&a, Some(&ns("shadowPath")));
    }
    l.setShadowPath(Some(&new));
}
/// Memory a process uses in bytes, as Activity Monitor counts it, and the processor seconds it has spent.
pub fn usage(pid: i32) -> (u64, f64) {
    unsafe extern "C" {
        fn proc_pid_rusage(pid: i32, flavor: i32, buf: *mut std::ffi::c_void) -> i32;
        fn mach_timebase_info(i: *mut [u32; 2]) -> i32;
    }
    // rusage_info_v4: a 16-byte id, then numbers: user time, system time, and eighth ri_phys_footprint.
    let (mut b, mut t) = ([0u64; 64], [1u32; 2]);
    unsafe { mach_timebase_info(&mut t) };
    if unsafe { proc_pid_rusage(pid, 4, b.as_mut_ptr().cast()) } != 0 {
        return (0, 0.0);
    }
    (b[9], (b[2] + b[3]) as f64 * t[0] as f64 / t[1] as f64 / 1e9)
}
pub fn set_alpha(v: &NSView, a: CGFloat, anim: bool) {
    if anim {
        let p: Retained<NSView> = unsafe { msg_send![v, animator] };
        p.setAlphaValue(a);
    } else {
        v.setAlphaValue(a);
    }
}

pub fn later(secs: f64, f: impl Fn() + 'static) {
    let b = RcBlock::new(move |_: std::ptr::NonNull<NSTimer>| f());
    unsafe { NSTimer::scheduledTimerWithTimeInterval_repeats_block(secs, false, &b) };
}

// --- menus -----------------------------------------------------------------

pub struct ActionIvars(Box<dyn Fn()>);
define_class!(
    /// Target of a menu item: runs a Rust closure.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "BrumeAction"]
    #[ivars = ActionIvars]
    pub struct Action;
    impl Action {
        #[unsafe(method(fire:))]
        fn fire(&self, _s: Option<&AnyObject>) {
            (self.ivars().0)()
        }
    }
    unsafe impl NSObjectProtocol for Action {}
);
impl Action {
    pub fn new(f: impl Fn() + 'static) -> Retained<Self> {
        let this = Self::alloc(mtm()).set_ivars(ActionIvars(Box::new(f)));
        unsafe { msg_send![super(this), init] }
    }
}

pub fn item(title: &str, key: &str, mods: NSEventModifierFlags, f: impl Fn() + 'static) -> Retained<NSMenuItem> {
    let a = Action::new(f);
    let i = unsafe { NSMenuItem::initWithTitle_action_keyEquivalent(NSMenuItem::alloc(mtm()), &ns(title), Some(sel!(fire:)), &ns(key)) };
    i.setKeyEquivalentModifierMask(mods);
    unsafe {
        i.setTarget(Some(&a));
        // The target is not retained by the item; this keeps it alive as long as the item.
        i.setRepresentedObject(Some(&a));
    }
    i
}
pub fn plain(title: &str, f: impl Fn() + 'static) -> Retained<NSMenuItem> {
    item(title, "", NSEventModifierFlags::empty(), f)
}
pub fn menu(title: &str) -> Retained<NSMenu> {
    let m = NSMenu::initWithTitle(NSMenu::alloc(mtm()), &ns(title));
    m.setAutoenablesItems(false);
    m
}
pub fn submenu(title: &str, m: &NSMenu) -> Retained<NSMenuItem> {
    let i = plain(title, || {});
    i.setSubmenu(Some(m));
    i
}

// --- text fields -----------------------------------------------------------

type OnText = Box<dyn Fn(&str)>;
type OnCommand = Box<dyn Fn(&str) -> bool>;
pub struct FieldIvars {
    change: OnText,
    command: OnCommand,
}
define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "BrumeFieldDelegate"]
    #[ivars = FieldIvars]
    pub struct FieldDelegate;
    unsafe impl NSObjectProtocol for FieldDelegate {}
    unsafe impl NSControlTextEditingDelegate for FieldDelegate {
        #[unsafe(method(controlTextDidChange:))]
        fn changed(&self, n: &NSNotification) {
            if let Some(f) = n.object().and_then(|o| o.downcast::<NSTextField>().ok()) {
                (self.ivars().change)(&f.stringValue().to_string());
            }
        }
        #[unsafe(method(control:textView:doCommandBySelector:))]
        fn command(&self, _c: &NSControl, _t: &NSTextView, s: objc2::runtime::Sel) -> bool {
            (self.ivars().command)(&s.name().to_string_lossy())
        }
    }
    unsafe impl NSTextFieldDelegate for FieldDelegate {}
);
impl FieldDelegate {
    /// Attaches to `f`; the caller keeps the result alive.
    pub fn attach(f: &NSTextField, change: impl Fn(&str) + 'static, command: impl Fn(&str) -> bool + 'static) -> Retained<Self> {
        let this = Self::alloc(mtm()).set_ivars(FieldIvars { change: Box::new(change), command: Box::new(command) });
        let this: Retained<Self> = unsafe { msg_send![super(this), init] };
        unsafe { f.setDelegate(Some(ProtocolObject::from_ref(&*this))) };
        this
    }
}

// --- dialogs ---------------------------------------------------------------

/// Shows a sheet. `done` gets the index of the chosen button and the text typed, if there was a field.
pub fn ask(win: &NSWindow, title: &str, body: &str, buttons: &[&str], field: Option<&str>, done: impl Fn(usize, String) + 'static) {
    let a = NSAlert::new(mtm());
    a.setMessageText(&ns(title));
    a.setInformativeText(&ns(body));
    for (i, t) in buttons.iter().enumerate() {
        let b = a.addButtonWithTitle(&ns(t));
        // Prompts can appear while someone is typing, so Return must not grant or delete anything.
        if i == 0 && buttons.len() > 1 && field.is_none() && *t != "OK" {
            b.setKeyEquivalent(&ns(""));
        }
    }
    let input = field.map(|t| {
        let f = NSTextField::textFieldWithString(&ns(t), mtm());
        f.setFrame(rect(0.0, 0.0, 260.0, 24.0));
        a.setAccessoryView(Some(&f));
        a.window().setInitialFirstResponder(Some(&f));
        f
    });
    let b = RcBlock::new(move |r: NSModalResponse| {
        #[cfg(feature = "test-hooks")]
        eprintln!("prompt answered {r}, event {:?}", NSApplication::sharedApplication(mtm()).currentEvent());
        // Anything but a button press, such as the window closing, is never a yes.
        let i = usize::try_from(r - NSAlertFirstButtonReturn).unwrap_or(usize::MAX);
        done(i, input.as_ref().map(|f| f.stringValue().to_string()).unwrap_or_default());
    });
    a.beginSheetModalForWindow_completionHandler(win, Some(&b));
}

/// Fetches `u` without cookies. `done` runs on the main thread with the body, or None on failure.
pub fn fetch(u: &NSURL, max: usize, done: impl Fn(Option<Vec<u8>>) + 'static) {
    thread_local!(static WAIT: RefCell<(usize, std::collections::HashMap<usize, Rc<dyn Fn(Option<Vec<u8>>)>>)> = RefCell::default());
    thread_local!(static NET: Retained<NSURLSession> = {
        let c = NSURLSessionConfiguration::ephemeralSessionConfiguration();
        c.setTimeoutIntervalForRequest(30.0);
        NSURLSession::sessionWithConfiguration(&c)
    });
    // The closure stays on this thread; only its number and the bytes cross over.
    let key = WAIT.with_borrow_mut(|w| {
        w.0 += 1;
        w.1.insert(w.0, Rc::new(done));
        w.0
    });
    let b = RcBlock::new(move |d: *mut NSData, r: *mut NSURLResponse, _e: *mut NSError| {
        let ok = unsafe { r.as_ref() }.and_then(|r| r.downcast_ref::<NSHTTPURLResponse>()).is_none_or(|r| (200..300).contains(&r.statusCode()));
        let body = unsafe { d.as_ref() }.filter(|d| ok && d.length() <= max && !d.is_empty()).map(|d| d.to_vec());
        on_main(move || {
            let f = WAIT.with_borrow_mut(|w| w.1.remove(&key));
            if let Some(f) = f {
                f(body.clone());
            }
        });
    });
    NET.with(|n| unsafe { n.dataTaskWithURL_completionHandler(u, &b) }.resume());
}

/// Queues `f` on the main thread from any thread.
pub fn on_main(f: impl Fn() + Send + 'static) {
    let b = RcBlock::new(f);
    unsafe { NSOperationQueue::mainQueue().addOperationWithBlock(&b) };
}

/// Reads a small picture that came from a website: common bitmap formats of sane size only, scaled to 64 pixels.
/// SVG and the many rarer formats macOS knows are refused, because this runs outside the page's sandbox.
pub fn image(data: &[u8]) -> Option<Retained<NSImage>> {
    use objc2_core_foundation::{CFRetained, CFType};
    use objc2_core_graphics::CGImage;
    use std::ptr::{NonNull, null};
    #[link(name = "ImageIO", kind = "framework")]
    unsafe extern "C" {
        static kCGImageSourceCreateThumbnailFromImageAlways: &'static NSString;
        static kCGImageSourceThumbnailMaxPixelSize: &'static NSString;
        static kCGImagePropertyPixelWidth: &'static NSString;
        static kCGImagePropertyPixelHeight: &'static NSString;
        fn CGImageSourceCreateWithData(d: &NSData, o: *const NSDictionary) -> Option<NonNull<CFType>>;
        fn CGImageSourceGetCount(s: &CFType) -> usize;
        fn CGImageSourceCopyPropertiesAtIndex(s: &CFType, i: usize, o: *const NSDictionary) -> *mut NSDictionary<NSString, AnyObject>;
        fn CGImageSourceCreateThumbnailAtIndex(s: &CFType, i: usize, o: &NSDictionary<NSString, NSNumber>) -> Option<NonNull<CGImage>>;
    }
    let known: [&[u8]; 6] = [b"\x89PNG", b"\xff\xd8\xff", b"GIF8", b"\0\0\x01\0", b"RIFF", b"BM"];
    if !known.iter().any(|m| data.starts_with(m)) {
        return None;
    }
    unsafe {
        let s = CFRetained::from_raw(CGImageSourceCreateWithData(&NSData::with_bytes(data), null())?);
        // An .ico holds several sizes: take the largest that is still reasonable.
        let size = |i: usize| -> Option<i64> {
            let p = Retained::from_raw(CGImageSourceCopyPropertiesAtIndex(&s, i, null()))?;
            let n = |k: &NSString| p.objectForKey(k).and_then(|v| v.downcast::<NSNumber>().ok()).map(|v| v.as_i64());
            let (w, h) = (n(kCGImagePropertyPixelWidth)?, n(kCGImagePropertyPixelHeight)?);
            (w > 0 && h > 0 && w <= 2048 && h <= 2048).then_some(w)
        };
        let (_, best) = (0..CGImageSourceGetCount(&s).min(16)).filter_map(|i| Some((size(i)?, i))).max()?;
        let o = NSDictionary::from_retained_objects(
            &[kCGImageSourceCreateThumbnailFromImageAlways, kCGImageSourceThumbnailMaxPixelSize],
            &[NSNumber::new_bool(true), NSNumber::new_i32(64)],
        );
        let c = CFRetained::from_raw(CGImageSourceCreateThumbnailAtIndex(&s, best, &o)?);
        Some(NSImage::initWithCGImage_size(NSImage::alloc(), &c, CGSize::new(32.0, 32.0)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn usage_is_plausible() {
        let me = std::process::id() as i32;
        let (t, a) = (std::time::Instant::now(), usage(me));
        while t.elapsed().as_millis() < 300 {}
        let b = usage(me);
        assert!((1..2000).contains(&(b.0 >> 20)), "{}", b.0);
        // Other tests run beside this one, so only the lower bound is tight.
        assert!((0.1..10.0).contains(&(b.1 - a.1)), "{}", b.1 - a.1);
        assert_eq!(usage(-1), (0, 0.0));
    }
    #[test]
    fn free_colours_survive() {
        let (a, z) = ([1.0, 0.2, 0.0], [0.0, 0.4, 1.0]);
        assert_eq!(accent(free(a, z)), (a, z));
        assert_eq!(accent(3), (COLORS[3].1, COLORS[3].2));
        let one = free_one([0.123, 0.5, 0.9]);
        assert_eq!(free_one(accent(one).0), one);
    }
    #[test]
    fn only_small_bitmaps_are_read() {
        let i = image(include_bytes!("../assets/icon-test.png")).unwrap();
        assert_eq!((i.size().width, i.isValid()), (32.0, true));
        for bad in [&b"<svg xmlns='http://www.w3.org/2000/svg'/>"[..], b"%PDF-1.4", b"\x89PNG broken", b""] {
            assert!(image(bad).is_none());
        }
    }
}

pub fn copy(s: &str) {
    let p = NSPasteboard::generalPasteboard();
    p.clearContents();
    p.setString_forType(&ns(s), unsafe { NSPasteboardTypeString });
}
