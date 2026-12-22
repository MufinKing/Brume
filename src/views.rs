//! The three view classes the whole interface is made of: `Pan` (container), `Btn` and `Row`.
use crate::util::*;
use objc2::rc::Retained;
use objc2::Message;
use objc2::runtime::{NSObjectProtocol, ProtocolObject};
use objc2::{DefinedClass, MainThreadOnly, define_class, msg_send};
use objc2_app_kit::*;
use objc2_core_foundation::{CGFloat, CGPoint, CGRect, CGSize};
use objc2_foundation::*;
use objc2_quartz_core::{CABasicAnimation, CAFrameRateRange, CAMediaTiming};
use std::cell::{Cell, OnceCell, RefCell};

type Hook = OnceCell<Box<dyn Fn()>>;

fn track(v: &NSView) {
    for a in v.trackingAreas().iter() {
        v.removeTrackingArea(&a);
    }
    let o = NSTrackingAreaOptions::MouseEnteredAndExited | NSTrackingAreaOptions::ActiveInKeyWindow | NSTrackingAreaOptions::InVisibleRect;
    let t = unsafe { NSTrackingArea::initWithRect_options_owner_userInfo(<NSTrackingArea as objc2::AnyThread>::alloc(), v.bounds(), o, Some(v), None) };
    v.addTrackingArea(&t);
}

// --- Pan -------------------------------------------------------------------

#[derive(Default)]
pub struct PanIvars {
    pub on_layout: Hook,
    pub on_theme: Hook,
    pub on_click: Hook,
    pub on_drag: OnceCell<Box<dyn Fn(CGFloat, CGFloat)>>,
    pub on_menu: OnceCell<Box<dyn Fn() -> Retained<NSMenu>>>,
    pub fixed: Cell<bool>,
    /// Where the pointer was at the last drag event, in the window.
    at: Cell<CGPoint>,
}
define_class!(
    /// Top-left origin container with hooks.
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[name = "BrumePan"]
    #[ivars = PanIvars]
    pub struct Pan;
    unsafe impl NSObjectProtocol for Pan {}
    impl Pan {
        #[unsafe(method(isFlipped))]
        fn flipped(&self) -> bool { true }
        #[unsafe(method(mouseDownCanMoveWindow))]
        fn moves(&self) -> bool { !self.ivars().fixed.get() && self.ivars().on_drag.get().is_none() && self.ivars().on_click.get().is_none() }
        #[unsafe(method(setFrameSize:))]
        fn set_size(&self, s: CGSize) {
            let old = self.frame().size;
            let _: () = unsafe { msg_send![super(self), setFrameSize: s] };
            if old != s && let Some(f) = self.ivars().on_layout.get() { f() }
        }
        #[unsafe(method(viewDidChangeEffectiveAppearance))]
        fn theme(&self) { if let Some(f) = self.ivars().on_theme.get() { f() } }
        #[unsafe(method(mouseDown:))]
        fn down(&self, e: &NSEvent) {
            self.ivars().at.set(e.locationInWindow());
            if let Some(f) = self.ivars().on_click.get() { f() }
            else if self.ivars().on_drag.get().is_none() {
                let _: () = unsafe { msg_send![super(self), mouseDown: e] };
            }
        }
        #[unsafe(method(mouseDragged:))]
        fn dragged(&self, e: &NSEvent) {
            // Not deltaX and deltaY: those can report movement the pointer never made.
            let p = e.locationInWindow();
            let old = self.ivars().at.replace(p);
            if let Some(f) = self.ivars().on_drag.get() { f(p.x - old.x, old.y - p.y) }
        }
        #[unsafe(method_id(menuForEvent:))]
        fn menu(&self, _e: &NSEvent) -> Option<Retained<NSMenu>> { self.ivars().on_menu.get().map(|f| f()) }
        #[unsafe(method(resetCursorRects))]
        fn cursors(&self) {
            if self.ivars().on_drag.get().is_some() {
                let c = if self.frame().size.width < self.frame().size.height { NSCursor::columnResizeCursor() } else { NSCursor::rowResizeCursor() };
                self.addCursorRect_cursor(self.bounds(), &c);
            }
        }
    }
);
impl Pan {
    pub fn new(r: CGRect) -> Retained<Self> {
        let this = Self::alloc(mtm()).set_ivars(PanIvars::default());
        let v: Retained<Self> = unsafe { msg_send![super(this), initWithFrame: r] };
        v.setWantsLayer(true);
        v
    }
}

// --- Btn -------------------------------------------------------------------

pub struct BtnIvars {
    icon: Retained<NSImageView>,
    sym: RefCell<(String, CGFloat)>,
    badge: Retained<NSTextField>,
    text: Retained<NSTextField>,
    act: RefCell<Option<std::rc::Rc<dyn Fn()>>>,
    menu: OnceCell<Box<dyn Fn() -> Retained<NSMenu>>>,
    off: Cell<bool>,
    on: Cell<bool>,
    hover: Cell<bool>,
}
define_class!(
    /// Icon button with a soft hover background.
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[name = "BrumeButton"]
    #[ivars = BtnIvars]
    pub struct Btn;
    unsafe impl NSObjectProtocol for Btn {}
    impl Btn {
        #[unsafe(method(isFlipped))]
        fn flipped(&self) -> bool { true }
        #[unsafe(method(mouseDownCanMoveWindow))]
        fn moves(&self) -> bool { false }
        #[unsafe(method(acceptsFirstMouse:))]
        fn first(&self, _e: Option<&NSEvent>) -> bool { true }
        #[unsafe(method_id(hitTest:))]
        fn hit(&self, p: CGPoint) -> Option<Retained<NSView>> {
            let inside: Option<Retained<NSView>> = unsafe { msg_send![super(self), hitTest: p] };
            inside.map(|_| self.retain().into_super())
        }
        #[unsafe(method(updateTrackingAreas))]
        fn areas(&self) { track(self) }
        #[unsafe(method(mouseEntered:))]
        fn enter(&self, _e: &NSEvent) { self.ivars().hover.set(true); fade(self); self.paint(false) }
        #[unsafe(method(mouseExited:))]
        fn exit(&self, _e: &NSEvent) { self.ivars().hover.set(false); fade(self); self.paint(false) }
        #[unsafe(method(mouseDown:))]
        fn down(&self, _e: &NSEvent) { self.paint(true) }
        #[unsafe(method(mouseUp:))]
        fn up(&self, e: &NSEvent) {
            self.paint(false);
            let p = self.convertPoint_fromView(e.locationInWindow(), None);
            let b = self.bounds().size;
            if p.x >= 0.0 && p.y >= 0.0 && p.x <= b.width && p.y <= b.height { self.press(); }
        }
        #[unsafe(method_id(menuForEvent:))]
        fn menu(&self, _e: &NSEvent) -> Option<Retained<NSMenu>> { self.ivars().menu.get().map(|f| f()) }
        #[unsafe(method(setFrameSize:))]
        fn size(&self, s: CGSize) {
            let _: () = unsafe { msg_send![super(self), setFrameSize: s] };
            self.arrange();
        }
        #[unsafe(method(accessibilityPerformPress))]
        fn ax_press(&self) -> bool { self.press() }
    }
);
impl Btn {
    pub fn new(symbol_name: &str, size: CGFloat, tip: &str, act: impl Fn() + 'static) -> Retained<Self> {
        let icon = NSImageView::new(mtm());
        icon.setImage(symbol(symbol_name, size).as_deref());
        icon.setContentTintColor(Some(&NSColor::labelColor()));
        let iv = BtnIvars { icon, sym: RefCell::new((symbol_name.into(), size)), badge: label(8.5, true), text: label(12.0, false), act: RefCell::new(Some(std::rc::Rc::new(act))), menu: OnceCell::new(), off: Cell::new(false), on: Cell::new(false), hover: Cell::new(false) };
        let this = Self::alloc(mtm()).set_ivars(iv);
        let v: Retained<Self> = unsafe { msg_send![super(this), initWithFrame: rect(0.0, 0.0, 28.0, 28.0)] };
        layer(&v).setCornerRadius(7.0);
        v.addSubview(&v.ivars().icon);
        v.addSubview(&v.ivars().text);
        let g = &v.ivars().badge;
        g.setTextColor(Some(&white(1.0, 1.0)));
        g.setAlignment(NSTextAlignment::Center);
        layer(g).setCornerRadius(6.0);
        fill(g, Some(&white(0.25, 0.95)));
        g.setHidden(true);
        v.addSubview(g);
        v.setAccessibilityElement(true);
        v.setAccessibilityRole(Some(unsafe { NSAccessibilityButtonRole }));
        v.set_tip(tip);
        v.arrange();
        v
    }
    pub fn set_tip(&self, t: &str) {
        self.setToolTip(Some(&ns(t)));
        self.setAccessibilityLabel(Some(&ns(t)));
    }
    pub fn set_menu(&self, f: impl Fn() -> Retained<NSMenu> + 'static) {
        let _ = self.ivars().menu.set(Box::new(f));
    }
    pub fn set_image(&self, i: Option<&NSImage>, tint: bool) {
        self.ivars().icon.setImage(i);
        self.ivars().icon.setContentTintColor(tint.then(NSColor::labelColor).as_deref());
        self.arrange();
    }
    /// A short count in the corner, as extensions use.
    pub fn set_badge(&self, t: &str) {
        let g = &self.ivars().badge;
        g.setHidden(t.is_empty());
        g.setStringValue(&ns(t));
        let w = (t.chars().count() as f64 * 6.0 + 7.0).min(28.0);
        g.setFrame(rect(self.bounds().size.width - w, 18.0, w, 12.0));
    }
    pub fn set_symbol(&self, name: &str, size: CGFloat) {
        let mut now = self.ivars().sym.borrow_mut();
        if now.0 != name || now.1 != size {
            *now = (name.into(), size);
            self.ivars().icon.setImage(symbol(name, size).as_deref());
        }
    }
    pub fn set_text(&self, t: &str) {
        self.ivars().text.setStringValue(&ns(t));
        self.arrange();
    }
    pub fn set_enabled(&self, e: bool) {
        if self.ivars().off.replace(!e) == e {
            set_alpha(self, if e { 1.0 } else { 0.35 }, false);
            self.setAccessibilityEnabled(e);
        }
    }
    pub fn set_on(&self, on: bool) {
        if self.ivars().on.replace(on) != on {
            self.paint(false);
        }
    }
    fn press(&self) -> bool {
        // Cloned out first: the action may replace or destroy this button.
        let f = self.ivars().act.borrow().clone();
        match f {
            Some(f) if !self.ivars().off.get() => {
                f();
                true
            }
            _ => false,
        }
    }
    fn paint(&self, down: bool) {
        let iv = self.ivars();
        let a = if iv.off.get() { 0.0 } else if down { 0.2 } else if iv.hover.get() { 0.12 } else if iv.on.get() { 0.16 } else { 0.0 };
        let base = if is_dark(self) { 1.0 } else { 0.0 };
        fill(self, Some(&white(base, a)));
    }
    fn arrange(&self) {
        let iv = self.ivars();
        let b = self.bounds().size;
        let has_text = !iv.text.stringValue().is_empty();
        if has_text {
            let x = if iv.icon.image().is_some() { 32.0 } else { 10.0 };
            iv.icon.setFrame(rect(8.0, (b.height - 18.0) / 2.0, 18.0, 18.0));
            iv.text.setFrame(rect(x, (b.height - 16.0) / 2.0, b.width - x - 6.0, 16.0));
        } else {
            let s = 18f64.min(b.height);
            iv.icon.setFrame(rect((b.width - s) / 2.0, (b.height - s) / 2.0, s, s));
        }
    }
}

// --- Row -------------------------------------------------------------------

/// Everything a row shows. Equal data means nothing is redrawn.
#[derive(Clone, PartialEq, Default)]
pub struct RowData {
    pub text: String,
    pub icon: Option<Retained<NSImage>>,
    pub symbol: &'static str,
    pub selected: bool,
    pub visible: bool,
    pub asleep: bool,
    pub loading: bool,
    pub audio: bool,
    pub tile: bool,
    /// Only the icon shows, for tabs in a narrow sidebar and pinned ones on top.
    pub mini: bool,
    pub header: bool,
    pub closable: bool,
    /// Close button in place of the icon instead of on the right.
    pub left: bool,
    pub indent: CGFloat,
    pub color: usize,
    /// Said by VoiceOver after the name.
    pub note: &'static str,
}

pub trait RowEvents {
    fn click(&self);
    fn close(&self);
    fn audio(&self);
    fn double(&self) {}
    fn menu(&self) -> Option<Retained<NSMenu>>;
    /// Mouse moved with the button held; the point is in window coordinates.
    fn drag(&self, _p: CGPoint) {}
    fn dropped(&self, _p: CGPoint) {}
    fn draggable(&self) -> bool {
        false
    }
    /// The file this row stands for. Dragging the row drags the file instead of the row.
    fn file(&self) -> Option<std::path::PathBuf> {
        None
    }
    fn close_tip(&self) -> &'static str {
        "Close tab"
    }
}

pub struct RowIvars {
    icon: Retained<NSImageView>,
    text: Retained<NSTextField>,
    close: OnceCell<Retained<Btn>>,
    sound: OnceCell<Retained<Btn>>,
    data: RefCell<RowData>,
    ev: std::rc::Rc<dyn RowEvents>,
    hover: Cell<bool>,
}
define_class!(
    /// A tab, folder or essential tile in the sidebar.
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[name = "BrumeRow"]
    #[ivars = RowIvars]
    pub struct Row;
    unsafe impl NSObjectProtocol for Row {}
    unsafe impl NSDraggingSource for Row {
        #[unsafe(method(draggingSession:sourceOperationMaskForDraggingContext:))]
        fn mask(&self, _s: &NSDraggingSession, _c: NSDraggingContext) -> NSDragOperation { NSDragOperation::Copy }
    }
    impl Row {
        #[unsafe(method(isFlipped))]
        fn flipped(&self) -> bool { true }
        #[unsafe(method(mouseDownCanMoveWindow))]
        fn moves(&self) -> bool { false }
        #[unsafe(method(acceptsFirstMouse:))]
        fn first(&self, _e: Option<&NSEvent>) -> bool { true }
        #[unsafe(method_id(hitTest:))]
        fn hit(&self, p: CGPoint) -> Option<Retained<NSView>> {
            let v: Option<Retained<NSView>> = unsafe { msg_send![super(self), hitTest: p] };
            v.map(|v| if v.isKindOfClass(<Btn as objc2::ClassType>::class()) { v } else { self.retain().into_super() })
        }
        #[unsafe(method(updateTrackingAreas))]
        fn areas(&self) { track(self) }
        #[unsafe(method(mouseEntered:))]
        fn enter(&self, _e: &NSEvent) { self.ivars().hover.set(true); fade(self); self.paint() }
        #[unsafe(method(mouseExited:))]
        fn exit(&self, _e: &NSEvent) { self.ivars().hover.set(false); fade(self); self.paint() }
        #[unsafe(method(mouseDown:))]
        fn down(&self, e: &NSEvent) { self.track_mouse(e) }
        #[unsafe(method(otherMouseUp:))]
        fn middle(&self, _e: &NSEvent) { if self.ivars().data.borrow().closable { self.ivars().ev.clone().close() } }
        #[unsafe(method_id(menuForEvent:))]
        fn menu(&self, _e: &NSEvent) -> Option<Retained<NSMenu>> { self.ivars().ev.clone().menu() }
        #[unsafe(method(setFrameSize:))]
        fn size(&self, s: CGSize) {
            let _: () = unsafe { msg_send![super(self), setFrameSize: s] };
            self.arrange();
        }
        #[unsafe(method(accessibilityPerformPress))]
        fn ax_press(&self) -> bool { self.ivars().ev.clone().click(); true }
        #[unsafe(method(accessibilityPerformShowMenu))]
        fn ax_menu(&self) -> bool {
            let (v, m): (&NSView, _) = (self, self.ivars().ev.clone().menu());
            m.is_some_and(|m| m.popUpMenuPositioningItem_atLocation_inView(None, CGPoint::new(20.0, 20.0), Some(v)))
        }
    }
);
impl Row {
    pub fn new(ev: std::rc::Rc<dyn RowEvents>) -> Retained<Self> {
        let icon = NSImageView::new(mtm());
        icon.setImageScaling(NSImageScaling::ScaleProportionallyUpOrDown);
        layer(&icon).setCornerRadius(3.0);
        let iv = RowIvars { icon, text: label(13.0, false), close: OnceCell::new(), sound: OnceCell::new(), data: RefCell::new(RowData { text: "\0".into(), ..Default::default() }), ev: ev.clone(), hover: Cell::new(false) };
        let this = Self::alloc(mtm()).set_ivars(iv);
        let v: Retained<Self> = unsafe { msg_send![super(this), initWithFrame: rect(0.0, 0.0, 0.0, 0.0)] };
        layer(&v).setCornerRadius(9.0);
        v.addSubview(&v.ivars().icon);
        v.addSubview(&v.ivars().text);
        let e = ev.clone();
        let close = Btn::new("xmark", 9.0, ev.close_tip(), move || e.close());
        let sound = Btn::new("speaker.wave.2.fill", 10.0, "Pause sound", move || ev.audio());
        for b in [&close, &sound] {
            b.setHidden(true);
            v.addSubview(b);
        }
        let _ = v.ivars().close.set(close);
        let _ = v.ivars().sound.set(sound);
        v.setAccessibilityElement(true);
        v.setAccessibilityRole(Some(unsafe { NSAccessibilityButtonRole }));
        v
    }

    pub fn text(&self) -> String {
        self.ivars().data.borrow().text.clone()
    }
    pub fn update(&self, d: RowData) {
        let iv = self.ivars();
        if *iv.data.borrow() == d {
            return;
        }
        let was = iv.data.replace(d.clone());
        if was.text != d.text {
            iv.text.setStringValue(&ns(&d.text));
            self.setToolTip(Some(&ns(&d.text)));
        }
        let state = [(d.selected, ", selected"), (d.asleep, ", asleep")].iter().filter(|x| x.0).map(|x| x.1).collect::<String>();
        self.setAccessibilityLabel(Some(&ns(&format!("{}{}{state}", d.text, d.note))));
        match &d.icon {
            Some(i) => {
                iv.icon.setImage(Some(i));
                iv.icon.setContentTintColor(None);
            }
            None => {
                iv.icon.setImage(symbol(if d.symbol.is_empty() { "globe" } else { d.symbol }, 13.0).as_deref());
                iv.icon.setContentTintColor(Some(&NSColor::secondaryLabelColor()));
            }
        }
        iv.text.setFont(Some(&font(if d.header { 12.0 } else { 13.0 }, d.header)));
        let c = if d.header { NSColor::secondaryLabelColor() } else { NSColor::labelColor() };
        iv.text.setTextColor(Some(&c));
        iv.icon.setAlphaValue(if d.asleep { 0.45 } else { 1.0 });
        iv.text.setAlphaValue(if d.asleep { 0.82 } else { 1.0 });
        if was.loading != d.loading {
            let l = layer(&iv.icon);
            if d.loading && !reduce_motion() {
                let a = CABasicAnimation::animationWithKeyPath(Some(&ns("opacity")));
                unsafe {
                    a.setFromValue(Some(&NSNumber::new_f64(1.0)));
                    a.setToValue(Some(&NSNumber::new_f64(0.25)));
                }
                a.setDuration(0.55);
                a.setAutoreverses(true);
                // The screen cannot rest while this runs, so it is slow and gives up on pages that never finish.
                a.setPreferredFrameRateRange(CAFrameRateRange { minimum: 15.0, maximum: 30.0, preferred: 30.0 });
                a.setRepeatCount(55.0);
                l.addAnimation_forKey(&a, Some(&ns("load")));
            } else {
                l.removeAnimationForKey(&ns("load"));
            }
        }
        self.arrange();
        self.paint();
    }

    pub fn paint(&self) {
        let iv = self.ivars();
        let d = iv.data.borrow();
        let dark = is_dark(self);
        let hover = iv.hover.get();
        let c = if d.selected {
            Some(if dark { white(1.0, 0.2) } else { white(1.0, 0.85) })
        } else if d.visible {
            Some(if dark { white(1.0, 0.12) } else { white(1.0, 0.5) })
        } else if hover && !(d.header && !d.closable) {
            Some(white(if dark { 1.0 } else { 0.0 }, 0.07))
        } else if d.tile {
            Some(white(if dark { 1.0 } else { 0.0 }, 0.05))
        } else {
            None
        };
        fill(self, c.as_deref());
        let l = layer(self);
        l.setShadowOpacity(if d.selected && !dark { 0.12 } else { 0.0 });
        l.setShadowRadius(2.0);
        l.setShadowOffset(CGSize::new(0.0, 1.0));
        if d.tile {
            l.setBorderWidth(if d.selected { 2.0 } else { 0.0 });
            l.setBorderColor(Some(&rgba(accent(d.color).0, 0.9).CGColor()));
        }
        let show = d.closable && !d.tile && !d.mini && hover;
        if iv.close.get().unwrap().isHidden() == show {
            iv.close.get().unwrap().setHidden(!show);
            drop(d);
            self.arrange();
        }
    }

    fn arrange(&self) {
        let iv = self.ivars();
        let (Some(close), Some(sound)) = (iv.close.get(), iv.sound.get()) else { return };
        let d = iv.data.borrow();
        let b = self.bounds().size;
        if d.selected {
            shadow_path(self, b, layer(self).cornerRadius(), false);
        }
        iv.text.setHidden(d.tile || d.mini);
        if d.tile || d.mini {
            let s = if d.tile { 20.0 } else { 16.0 };
            iv.icon.setHidden(false);
            iv.icon.setFrame(rect((b.width - s) / 2.0, (b.height - s) / 2.0, s, s));
            // Small, in the corner, so the icon stays clickable.
            sound.setHidden(!d.audio || d.tile);
            sound.setFrame(rect(b.width - 15.0, 0.0, 15.0, 15.0));
            return;
        }
        let x = 10.0 + d.indent;
        iv.icon.setFrame(rect(x, (b.height - 16.0) / 2.0, 16.0, 16.0));
        let mut right = b.width - 6.0;
        iv.icon.setHidden(d.left && !close.isHidden());
        if !close.isHidden() && d.left {
            close.setFrame(rect(x - 3.0, (b.height - 22.0) / 2.0, 22.0, 22.0));
        } else if !close.isHidden() {
            close.setFrame(rect(right - 22.0, (b.height - 22.0) / 2.0, 22.0, 22.0));
            right -= 24.0;
        }
        sound.setHidden(!d.audio);
        if d.audio {
            sound.setFrame(rect(right - 22.0, (b.height - 22.0) / 2.0, 22.0, 22.0));
            right -= 24.0;
        }
        iv.text.setFrame(rect(x + 23.0, (b.height - 17.0) / 2.0, right - x - 25.0, 17.0));
    }

    fn track_mouse(&self, e: &NSEvent) {
        let ev = self.ivars().ev.clone();
        if e.clickCount() == 2 {
            return ev.double();
        }
        let (start, Some(w)) = (e.locationInWindow(), self.window()) else { return };
        let me = self.retain();
        let origin = me.frame().origin;
        let mut moved = false;
        loop {
            let Some(n) = w.nextEventMatchingMask(NSEventMask::LeftMouseDragged | NSEventMask::LeftMouseUp) else { break };
            let p = n.locationInWindow();
            if n.r#type() == NSEventType::LeftMouseUp {
                if moved {
                    layer(&me).setZPosition(0.0);
                    me.setAlphaValue(1.0);
                    ev.dropped(p);
                } else {
                    ev.click();
                }
                break;
            }
            let far = (p.x - start.x).abs() > 5.0 || (p.y - start.y).abs() > 5.0;
            if far && let Some(f) = ev.file() {
                let u = NSURL::fileURLWithPath(&ns(&f.to_string_lossy()));
                let i = NSDraggingItem::initWithPasteboardWriter(<NSDraggingItem as objc2::AnyThread>::alloc(), ProtocolObject::from_ref(&*u));
                let at = me.convertPoint_fromView(p, None);
                let img = me.ivars().icon.image();
                unsafe { i.setDraggingFrame_contents(rect(at.x - 16.0, at.y - 16.0, 32.0, 32.0), img.as_deref().map(|i| i as &objc2::runtime::AnyObject)) };
                me.beginDraggingSessionWithItems_event_source(&NSArray::from_retained_slice(&[i]), e, ProtocolObject::from_ref(&*me));
                return ev.drag(p);
            }
            if !moved && ev.draggable() && far {
                moved = true;
                layer(&me).setZPosition(100.0);
                me.setAlphaValue(0.8);
            }
            if moved {
                // Window coordinates grow upwards, the sidebar's downwards.
                me.setFrameOrigin(CGPoint::new(origin.x + (p.x - start.x), origin.y - (p.y - start.y)));
                ev.drag(p);
            }
        }
    }
}

