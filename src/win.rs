//! One browser window: its tabs, panes, overlays and layout.
use crate::app::app;
use crate::bar::{FindBar, Switcher, UrlBar};
use crate::downloads::Downloads;
use crate::model::{Id, Section, Session};
use crate::sidebar::Sidebar;
use crate::util::*;
use crate::views::{Btn, Pan};
use crate::web::{self, Kind, Live, kind};
use crate::address;
use block2::RcBlock;
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, NSObject, NSObjectProtocol, ProtocolObject};
use objc2::{AnyThread, DefinedClass, MainThreadOnly, define_class, msg_send};
use objc2_app_kit::*;
use objc2_core_foundation::{CGPoint, CGRect, CGSize};
use objc2_core_graphics::CGColor;
use objc2_foundation::*;
use objc2_quartz_core::*;
use objc2_web_kit::*;
use std::cell::{Cell, OnceCell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::time::{Duration, Instant};

const GAP: f64 = 8.0;
/// Height of the bar with the address, and of the tabs when they are on top.
const TOP: f64 = 44.0;
const STRIP: f64 = 40.0;
/// How far below the window's edge the bar and tabs float. The window buttons can't follow them lower.
const EDGE: f64 = 4.0;
/// Width of the sidebar when it shows only icons.
const NARROW: f64 = 60.0;

/// What decides where the parts of a window go.
#[derive(Clone, Copy)]
struct Look {
    size: (f64, f64),
    /// 0 left, 1 right, 2 on top.
    tabs: u8,
    bar: bool,
    narrow: bool,
    /// What compact mode hides here: the tabs, the bar.
    hide: (bool, bool),
    reveal: bool,
    side: f64,
    margin: f64,
}
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Lights {
    Tabs,
    Bar,
}
struct Geo {
    tabs: CGRect,
    bar: CGRect,
    page: CGRect,
    /// The part that makes room for the window buttons.
    lights: Lights,
}
fn geo(l: Look) -> Geo {
    let (w, h) = l.size;
    let (ht, hb) = (l.hide.0, l.hide.1 && l.bar);
    let bar_h = if l.bar && !hb { TOP } else { 0.0 };
    if l.tabs == 2 {
        let strip = if ht { 0.0 } else { STRIP };
        let tabs = if !ht { rect(0.0, 0.0, w, STRIP) } else { rect(GAP, if l.reveal { bar_h + EDGE } else { -STRIP - 20.0 }, w - 2.0 * GAP, STRIP) };
        // Floating, the bar goes under the tabs, wherever they are.
        let under = if ht { EDGE + STRIP + 4.0 } else { STRIP + 4.0 };
        let bar = if !hb { rect(GAP, strip, w - 2.0 * GAP, TOP) } else { rect(GAP, if l.reveal { under } else { -TOP - 20.0 }, w - 2.0 * GAP, TOP) };
        let y = (strip + bar_h).max(l.margin);
        return Geo { tabs, bar, page: rect(l.margin, y, w - 2.0 * l.margin, h - y - l.margin), lights: if ht && !hb { Lights::Bar } else { Lights::Tabs } };
    }
    let right = l.tabs == 1;
    let side = if ht { 0.0 } else { l.side };
    // The page touches the sidebar, which has a margin of its own.
    let (x0, x1) = if ht { (l.margin, w - l.margin) } else if right { (l.margin, w - side) } else { (side, w - l.margin) };
    let y = bar_h.max(l.margin);
    let page = rect(x0, y, x1 - x0, h - y - l.margin);
    // A narrow sidebar has no room for the window buttons, so the bar runs above it.
    let (b0, b1) = if l.narrow && !hb || ht { (GAP, w - GAP) } else if right { (GAP, w - side) } else { (side, w - GAP) };
    let bar = if !hb { rect(b0, 0.0, b1 - b0, TOP) } else { rect(b0 + GAP, if l.reveal { EDGE } else { -TOP - 20.0 }, b1 - b0 - 2.0 * GAP, TOP) };
    let tabs = if ht {
        let y = if hb { EDGE + TOP + GAP } else { bar_h.max(GAP) };
        let out = if right { w + 20.0 } else { -l.side - 20.0 };
        rect(if !l.reveal { out } else if right { w - l.side - GAP } else { GAP }, y, l.side, h - y - GAP)
    } else {
        let y = if l.narrow { bar_h } else { 0.0 };
        rect(if right { w - l.side } else { 0.0 }, y, l.side, h - y)
    };
    Geo { tabs, bar, page, lights: if l.narrow || l.bar && (ht || right) { Lights::Bar } else { Lights::Tabs } }
}
/// A button that floats over a page.
fn pill(symbol: &str, tip: &str, text: &str, size: (f64, f64), act: impl Fn() + 'static) -> Retained<Pan> {
    let v = Pan::new(rect(0.0, 0.0, size.0, size.1));
    v.ivars().fixed.set(true);
    let back = panel(9.0);
    back.setFrame(v.bounds());
    v.addSubview(&back);
    let b = Btn::new(symbol, 11.0, tip, act);
    b.set_text(text);
    b.setFrame(rect(3.0, 3.0, size.0 - 6.0, size.1 - 6.0));
    v.addSubview(&b);
    let l = layer(&v);
    l.setShadowOpacity(0.3);
    l.setShadowRadius(8.0);
    l.setShadowOffset(CGSize::new(0.0, 2.0));
    shadow_path(&v, v.bounds().size, 9.0, false);
    v
}
/// Size of the "Add to Brume" button.
const ADD: (f64, f64) = (150.0, 40.0);
/// Size of the password offer.
const OFFER: (f64, f64) = (190.0, 36.0);

pub struct Glance {
    pub tab: Id,
    shade: Retained<Pan>,
    tools: Retained<Pan>,
    /// The site shown, since the address pill still names the tab behind.
    site: Retained<Btn>,
    from: CGRect,
}

pub struct Win {
    pub id: u64,
    pub private: bool,
    pub ns: Retained<NSWindow>,
    pub root: Retained<Pan>,
    tint: Retained<Pan>,
    grad: Retained<CAGradientLayer>,
    pub area: Retained<Pan>,
    empty: Retained<NSTextField>,
    pub side: Sidebar,
    pub bar: UrlBar,
    pub find: FindBar,
    pub switch: Switcher,
    pub dls: Downloads,
    toast: Retained<Pan>,
    toast_text: Retained<NSTextField>,
    toast_n: Cell<u64>,
    /// Offers a password under the sign-in field in use.
    offer: Retained<Pan>,
    /// Counts offers, so a late answer about an earlier one is dropped.
    offer_n: Cell<u64>,
    pub s: RefCell<Session>,
    lives: RefCell<HashMap<Id, Rc<Live>>>,
    /// Back/forward history and scroll position of sleeping tabs.
    parked: RefCell<HashMap<Id, Retained<AnyObject>>>,
    pub glance: RefCell<Option<Glance>>,
    dividers: RefCell<Vec<Retained<Pan>>>,
    /// The handle on each page of a split, to move it or take it out.
    grips: RefCell<Vec<Retained<Pan>>>,
    pub compact: Cell<bool>,
    pub reveal: Cell<bool>,
    private_data: OnceCell<Retained<WKWebsiteDataStore>>,
    private_pool: OnceCell<Retained<web::Pool>>,
    /// What the page menu asked to do with the next link WebKit hands over, and when.
    pub next_link: Cell<Option<(web::How, Instant)>>,
    del: Retained<WinDelegate>,
}

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "BrumeWindowDelegate"]
    #[ivars = u64]
    pub struct WinDelegate;
    unsafe impl NSObjectProtocol for WinDelegate {}
    unsafe impl NSWindowDelegate for WinDelegate {
        #[unsafe(method(windowWillClose:))]
        fn closing(&self, _n: &NSNotification) { app().window_closed(*self.ivars()) }
        #[unsafe(method(windowDidBecomeKey:))]
        fn key(&self, _n: &NSNotification) {
            if let Some(w) = app().win(*self.ivars()) { app().ext.window_focused(&w) }
        }
        #[unsafe(method(windowDidResignKey:))]
        fn unkey(&self, _n: &NSNotification) {
            if let Some(w) = app().win(*self.ivars()) { w.switch.cancel(); }
        }
        #[unsafe(method(windowDidMove:))]
        fn moved(&self, _n: &NSNotification) { app().touch() }
        #[unsafe(method(windowDidResize:))]
        fn resized(&self, _n: &NSNotification) {
            if let Some(w) = app().win(*self.ivars()) { w.place_lights() }
        }
        #[unsafe(method(windowDidExitFullScreen:))]
        fn unfull(&self, _n: &NSNotification) {
            if let Some(w) = app().win(*self.ivars()) { w.place_lights() }
        }
    }
);

impl Win {
    pub fn new(id: u64, private: bool, s: Session, frame: Option<CGRect>) -> Rc<Win> {
        let style = NSWindowStyleMask::Titled | NSWindowStyleMask::Closable | NSWindowStyleMask::Miniaturizable | NSWindowStyleMask::Resizable | NSWindowStyleMask::FullSizeContentView;
        let r = rect(0.0, 0.0, 1280.0, 820.0);
        let nsw = unsafe { NSWindow::initWithContentRect_styleMask_backing_defer(NSWindow::alloc(mtm()), r, style, NSBackingStoreType::Buffered, false) };
        unsafe { nsw.setReleasedWhenClosed(false) };
        nsw.setTitlebarAppearsTransparent(true);
        nsw.setTitleVisibility(NSWindowTitleVisibility::Hidden);
        nsw.setMovableByWindowBackground(true);
        nsw.setMinSize(CGSize::new(560.0, 400.0));
        nsw.setTabbingMode(NSWindowTabbingMode::Disallowed);
        nsw.setAcceptsMouseMovedEvents(true);
        if private {
            nsw.setAppearance(NSAppearance::appearanceNamed(unsafe { NSAppearanceNameDarkAqua }).as_deref());
        }
        match frame.filter(|f| f.size.width >= 560.0 && f.size.height >= 400.0) {
            Some(f) => nsw.setFrame_display(f, false),
            None => nsw.center(),
        }

        let root = Pan::new(r);
        let blur = NSVisualEffectView::new(mtm());
        blur.setMaterial(NSVisualEffectMaterial::UnderWindowBackground);
        blur.setBlendingMode(NSVisualEffectBlendingMode::BehindWindow);
        blur.setFrame(root.bounds());
        blur.setAutoresizingMask(NSAutoresizingMaskOptions::ViewWidthSizable | NSAutoresizingMaskOptions::ViewHeightSizable);
        root.addSubview(&blur);
        let tint = Pan::new(root.bounds());
        let grad = CAGradientLayer::new();
        layer(&tint).addSublayer(&grad);
        root.addSubview(&tint);
        let area = Pan::new(root.bounds());
        root.addSubview(&area);
        let empty = label(15.0, false);
        empty.setTextColor(Some(&NSColor::secondaryLabelColor()));
        empty.setAlignment(NSTextAlignment::Center);
        empty.setStringValue(&ns(if private { "Private window. Nothing here is saved.  \u{2318}T to open a page" } else { "\u{2318}T to open a page" }));
        area.addSubview(&empty);

        let side = Sidebar::new(id);
        root.addSubview(&side.top);
        root.addSubview(&side.pan);
        let find = FindBar::new(id);
        root.addSubview(&find.pan);
        let bar = UrlBar::new(id);
        root.addSubview(&bar.shade);
        let switch = Switcher::new(id);
        root.addSubview(&switch.pan);
        let dls = Downloads::new(id);
        root.addSubview(&dls.pan);
        let toast = Pan::new(rect(0.0, 0.0, 10.0, 34.0));
        layer(&toast).setCornerRadius(17.0);
        fill(&toast, Some(&white(0.1, 0.92)));
        toast.setAlphaValue(0.0);
        toast.setHidden(true);
        let toast_text = label(13.0, false);
        toast_text.setTextColor(Some(&white(1.0, 1.0)));
        toast.addSubview(&toast_text);
        root.addSubview(&toast);
        let offer = pill("key.fill", "Fill in a password from Apple Passwords", "Fill with Passwords\u{2026}", OFFER, move || if let Some(w) = app().win(id) {
            w.offer.removeFromSuperview();
            w.fill_password()
        });
        nsw.setContentView(Some(&root));

        let del = {
            let this = WinDelegate::alloc(mtm()).set_ivars(id);
            let d: Retained<WinDelegate> = unsafe { msg_send![super(this), init] };
            nsw.setDelegate(Some(ProtocolObject::from_ref(&*d)));
            d
        };
        let compact = app_compact();
        let w = Rc::new(Win {
            id, private, ns: nsw, root, tint, grad, area, empty, side, bar, find, switch, dls, toast, toast_text, offer, offer_n: Cell::new(0),
            toast_n: Cell::new(0),
            s: RefCell::new(s),
            lives: RefCell::default(),
            parked: RefCell::default(),
            glance: RefCell::default(),
            dividers: RefCell::default(),
            grips: RefCell::default(),
            compact: Cell::new(compact),
            reveal: Cell::new(false),
            private_data: OnceCell::new(),
            private_pool: OnceCell::new(),
            next_link: Cell::new(None),
            del,
        });
        let _ = w.root.ivars().on_layout.set(Box::new(move || if let Some(w) = app().win(id) { w.layout(false) }));
        let _ = w.root.ivars().on_theme.set(Box::new(move || if let Some(w) = app().win(id) { w.repaint() }));
        w
    }

    pub fn show(self: &Rc<Self>) {
        self.repaint();
        self.refresh(false);
        self.layout(false);
        self.ns.makeKeyAndOrderFront(None);
        self.place_lights();
        let _ = &self.del;
    }

    // --- layout ---

    fn look(&self) -> Look {
        let b = self.root.bounds().size;
        let s = app().settings.borrow();
        let (on, bar) = (self.compact.get(), s.bar());
        Look {
            size: (b.width, b.height),
            tabs: s.tabs,
            bar,
            narrow: s.narrow(),
            hide: (on && !(bar && s.compact_hide == 1), on && bar && s.compact_hide >= 1),
            reveal: self.reveal.get(),
            side: if s.narrow() { NARROW } else { self.side_width() },
            margin: s.margin,
        }
    }
    /// The part that makes room for the window buttons.
    pub fn lights(&self) -> Lights {
        geo(self.look()).lights
    }

    /// Lines the window buttons up with the row they share, and hides them with it.
    pub fn place_lights(&self) {
        let full = self.ns.styleMask().contains(NSWindowStyleMask::FullScreen);
        let k = self.look();
        let g = geo(k);
        let (r, hidden) = match g.lights { Lights::Tabs => (g.tabs, k.hide.0), Lights::Bar => (g.bar, k.hide.1) };
        let (x, y) = if g.lights == Lights::Tabs && k.tabs != 2 { (r.origin.x + 18.0, r.origin.y + 20.0) } else { (r.origin.x.max(GAP) + 10.0, r.origin.y + r.size.height / 2.0) };
        for (i, b) in [NSWindowButton::CloseButton, NSWindowButton::MiniaturizeButton, NSWindowButton::ZoomButton].into_iter().enumerate() {
            let Some(b) = self.ns.standardWindowButton(b) else { continue };
            b.setHidden(hidden && !k.reveal && !full);
            if !full && let Some(h) = unsafe { b.superview() }.map(|v| v.frame().size.height) {
                b.setFrameOrigin(CGPoint::new(x + 20.0 * i as f64, (h - y - b.frame().size.height / 2.0).max(0.0)));
            }
        }
    }

    pub fn side_width(&self) -> f64 {
        app().settings.borrow().sidebar_width.clamp(180.0, 420.0)
    }

    pub fn layout(self: &Rc<Self>, anim: bool) {
        let b = self.root.bounds().size;
        let k = self.look();
        let g = geo(k);
        instantly(|| {
            self.tint.setFrame(rect(0.0, 0.0, b.width, b.height));
            self.grad.setFrame(rect(0.0, 0.0, b.width, b.height));
        });
        set_frame(&self.side.pan, g.tabs, anim);
        self.side.top.setHidden(!k.bar);
        set_frame(&self.side.top, g.bar, anim);
        self.side.set_floating(k.hide.0, k.hide.1);
        self.side.arrange_top(self);
        let p = g.page;
        set_frame(&self.area, p, anim);
        let a = CGSize::new(p.size.width.max(0.0), p.size.height.max(0.0));
        self.empty.setFrame(rect(20.0, a.height / 2.0 - 12.0, a.width - 40.0, 24.0));
        self.layout_panes(a, anim);
        self.find.pan.setFrame(rect(p.origin.x + a.width - 348.0, p.origin.y + 10.0, 336.0, 40.0));
        self.bar.shade.setFrame(rect(0.0, 0.0, b.width, b.height));
        self.bar.layout();
        if self.dls.is_open() {
            self.dls.place(self);
        }
        self.place_toast();
        self.place_lights();
    }

    pub fn repaint(self: &Rc<Self>) {
        let c = self.s.borrow().cur_ws().color;
        let (a, z) = accent(c);
        let dark = is_dark(&self.root);
        let alpha = if self.private { 0.0 } else if dark { 0.22 } else { 0.38 };
        let alpha = alpha * app().settings.borrow().tint;
        let (a, z) = (rgba(a, alpha.min(1.0)), rgba(z, (alpha * 0.6).min(1.0)));
        let (ca, cz) = (a.CGColor(), z.CGColor());
        let arr: Retained<NSArray<AnyObject>> = NSArray::from_retained_slice(&[cg_any(&ca), cg_any(&cz)]);
        unsafe { self.grad.setColors(Some(&arr)) };
        self.grad.setStartPoint(CGPoint::new(0.0, 0.0));
        self.grad.setEndPoint(CGPoint::new(1.0, 1.0));
        for l in self.lives.borrow().values() {
            self.paint_live(l);
        }
        self.side.repaint();
        self.bar.repaint();
    }

    /// Rebuilds the sidebar from the session.
    pub fn refresh(self: &Rc<Self>, anim: bool) {
        self.side.refresh(self, anim);
        // Not drawn, but Mission Control, the Window menu and VoiceOver use it.
        let t = { let s = self.s.borrow(); s.active().and_then(|a| s.tab(a)).map(|t| t.label().to_string()) };
        self.ns.setTitle(&ns(t.as_deref().unwrap_or("Brume")));
        if !self.private {
            app().touch();
        }
    }

    // --- tabs ---

    pub fn live(&self, id: Id) -> Option<Rc<Live>> {
        self.lives.borrow().get(&id).cloned()
    }
    pub fn lives(&self) -> Vec<(Id, Rc<Live>)> {
        self.lives.borrow().iter().map(|(a, b)| (*a, b.clone())).collect()
    }
    pub fn tab_url(&self, id: Id) -> Option<String> {
        self.s.borrow().tab(id).map(|t| t.url.clone())
    }
    pub fn active(&self) -> Option<Id> {
        self.s.borrow().active()
    }
    pub fn active_live(&self) -> Option<Rc<Live>> {
        self.live(self.active()?)
    }

    /// The preview if one is open, else the active tab.
    pub fn focused_live(&self) -> Option<Rc<Live>> {
        let g = self.glance.borrow().as_ref().map(|g| g.tab);
        g.and_then(|g| self.live(g)).or_else(|| self.active_live())
    }
    pub fn focus_page(&self) {
        if let Some(l) = self.active_live() {
            self.ns.makeFirstResponder(Some(&l.web));
        }
    }

    pub fn pool(&self) -> Retained<web::Pool> {
        if self.private { self.private_pool.get_or_init(web::new_pool).clone() } else { app().pool.clone() }
    }
    pub fn data_store(&self, ws: Id) -> Retained<WKWebsiteDataStore> {
        unsafe {
            if self.private {
                return self.private_data.get_or_init(|| WKWebsiteDataStore::nonPersistentDataStore(mtm())).clone();
            }
            let p = self.s.borrow().workspaces.iter().find(|w| w.id == ws).and_then(|w| w.profile.clone());
            match p.and_then(|p| NSUUID::initWithUUIDString(NSUUID::alloc(), &ns(&p))) {
                Some(u) => WKWebsiteDataStore::dataStoreForIdentifier(&u, mtm()),
                None => WKWebsiteDataStore::defaultDataStore(mtm()),
            }
        }
    }

    fn add_live(self: &Rc<Self>, id: Id, u: &str) -> Option<Rc<Live>> {
        let ws = self.s.borrow().tab(id).map(|t| t.ws).unwrap_or(self.s.borrow().ws);
        let c = web::config(self, u, ws)?;
        let l = web::make(self, id, kind(u), &c);
        self.lives.borrow_mut().insert(id, l.clone());
        self.paint_live(&l);
        Some(l)
    }
    fn paint_live(&self, l: &Live) {
        let c = self.s.borrow().cur_ws().color;
        fill(&l.bar, Some(&rgba(accent(c).0, 1.0)));
        fill(&l.clip, Some(&NSColor::windowBackgroundColor()));
        layer(&l.clip).setCornerRadius(app().settings.borrow().corners);
        let s = layer(&l.pane);
        s.setShadowOpacity(0.18);
        s.setShadowRadius(5.0);
        s.setShadowOffset(CGSize::new(0.0, 1.0));
    }

    /// Wakes a tab: restores its history if it slept, else loads its address.
    pub fn wake(self: &Rc<Self>, id: Id) -> Option<Rc<Live>> {
        if let Some(l) = self.live(id) {
            return Some(l);
        }
        if app().loading.get() > 0 {
            return None;
        }
        let u = self.tab_url(id)?;
        let l = self.add_live(id, &u)?;
        let parked = self.parked.borrow_mut().remove(&id);
        match parked {
            Some(p) if l.kind == Kind::Web => {
                l.sync_rules(&u);
                unsafe { l.web.setInteractionState(Some(&p)) }
            }
            _ => l.load(&u),
        }
        Some(l)
    }

    pub fn sleep(self: &Rc<Self>, id: Id) {
        let l = self.lives.borrow_mut().remove(&id);
        let Some(l) = l else { return };
        if l.kind == Kind::Web && let Some(st) = unsafe { l.web.interactionState() } {
            self.parked.borrow_mut().insert(id, st);
        }
        l.detach();
    }
    pub fn sleep_all(self: &Rc<Self>) {
        for (id, _) in self.lives() {
            self.sleep(id);
        }
    }
    pub fn drop_live(self: &Rc<Self>, id: Id) {
        self.sleep(id);
        self.parked.borrow_mut().remove(&id);
    }

    /// Opens an address in a new tab. `from` is the tab holding the link, if any.
    pub fn open(self: &Rc<Self>, u: &str, from: Option<Id>, focus: bool) -> Id {
        let id = {
            let mut s = self.s.borrow_mut();
            let ws = s.ws;
            s.add_tab(u, ws, from)
        };
        app().ext.tab_opened(self, id);
        if focus {
            self.select(id);
        } else {
            self.wake(id);
            self.refresh(true);
            self.toast("Opened in a new tab");
        }
        id
    }

    pub fn adopt_popup(self: &Rc<Self>, from: Id, u: &str, c: &WKWebViewConfiguration) -> Option<Retained<WKWebView>> {
        // Internal pages never open popups, and a popup must not point at one.
        if self.live(from).is_some_and(|l| l.kind == Kind::Internal) || kind(u) == Kind::Internal {
            return None;
        }
        let id = {
            let mut s = self.s.borrow_mut();
            let ws = s.tab(from).filter(|t| t.section != Section::Essential).map(|t| t.ws).unwrap_or(s.ws);
            s.add_tab(if u.is_empty() { "about:blank" } else { u }, ws, Some(from))
        };
        // The configuration came from the opener. Sharing its scripts and rules would let the popup switch them.
        web::own_controller(c);
        let l = web::make(self, id, kind(u), c);
        l.sync_rules(u);
        self.lives.borrow_mut().insert(id, l.clone());
        self.paint_live(&l);
        app().ext.tab_opened(self, id);
        self.select(id);
        Some(l.web.clone())
    }

    pub fn select(self: &Rc<Self>, id: Id) {
        self.close_glance(false);
        self.bar.close(self);
        let (old, old_ws) = {
            let s = self.s.borrow();
            (s.active(), s.ws)
        };
        if !self.s.borrow_mut().activate(id) {
            return;
        }
        self.after_switch(old, old_ws);
    }

    /// Brings the window in line with the session after the active tab or workspace changed.
    pub fn after_switch(self: &Rc<Self>, old: Option<Id>, old_ws: Id) {
        let (now, ws) = {
            let s = self.s.borrow();
            (s.active(), s.ws)
        };
        if old != now {
            self.find.hide(self);
        }
        self.refresh(true);
        self.layout(false);
        if ws != old_ws {
            self.repaint();
        }
        if let Some(l) = self.active_live() {
            self.ns.makeFirstResponder(Some(&l.web));
        }
        if let Some(n) = now.filter(|n| Some(*n) != old) {
            app().ext.tab_activated(self, n, old);
        }
    }

    pub fn switch_ws(self: &Rc<Self>, ws: Id) {
        self.close_glance(false);
        let (old, old_ws) = {
            let mut s = self.s.borrow_mut();
            let r = (s.active(), s.ws);
            if s.workspaces.iter().any(|w| w.id == ws) {
                s.ws = ws;
            }
            r
        };
        self.after_switch(old, old_ws);
    }

    /// Loads an address in an existing tab.
    pub fn navigate(self: &Rc<Self>, id: Id, u: &str) {
        if let Some(t) = self.s.borrow_mut().tab_mut(id) {
            t.url = u.into();
        } else {
            return;
        }
        self.parked.borrow_mut().remove(&id);
        match self.live(id) {
            Some(l) if l.kind == kind(u) && l.kind != Kind::Extension => l.load(u),
            // Pages of a different kind need a view with different rights.
            Some(_) => {
                self.drop_live(id);
                self.wake(id);
                self.layout(false);
                if self.active() == Some(id) {
                    self.focus_page();
                }
            }
            None => {
                self.wake(id);
            }
        }
        self.refresh(false);
    }

    /// Closes a tab. Pinned tabs go back to their home page and sleep instead, unless `force`.
    pub fn close_tab(self: &Rc<Self>, id: Id, force: bool) {
        if self.glance.borrow().as_ref().is_some_and(|g| g.tab == id) {
            return self.close_glance(true);
        }
        let (old, ws, keep) = {
            let s = self.s.borrow();
            let Some(t) = s.tab(id) else { return };
            (s.active(), s.ws, t.section != Section::Normal && !force)
        };
        if keep {
            self.drop_live(id);
            {
                let mut s = self.s.borrow_mut();
                s.unsplit(id);
                s.replace_active(id);
                if let Some(t) = s.tab_mut(id)
                    && let Some(h) = t.home.clone()
                {
                    t.url = h;
                }
            }
            return self.after_switch(old, ws);
        }
        self.close_tabs(&[id]);
    }

    /// Closes tabs for good, all at once, so none of them is woken to replace another.
    pub fn close_tabs(self: &Rc<Self>, ids: &[Id]) {
        let (old, ws) = (self.active(), self.s.borrow().ws);
        for id in ids {
            app().ext.tab_closed(self, *id);
        }
        self.s.borrow_mut().remove(ids);
        for id in ids {
            self.drop_live(*id);
        }
        self.after_switch(old, ws);
    }

    pub fn reopen_tab(self: &Rc<Self>) {
        let ids = self.s.borrow_mut().reopen();
        for id in &ids {
            app().ext.tab_opened(self, *id);
        }
        match ids.last() {
            Some(id) => self.select(*id),
            None => self.toast("No closed tab to reopen"),
        }
    }

    pub fn split(self: &Rc<Self>, base: Id, new: Id, stacked: Option<bool>) {
        if self.s.borrow_mut().split_with(base, new, stacked) {
            self.select(new);
        } else {
            self.toast("A split holds up to 4 different tabs");
        }
    }

    /// Takes a tab out of its split. The other pages stay in view.
    pub fn take_out(self: &Rc<Self>, id: Id) {
        if self.s.borrow().split_of(id).is_none() {
            return;
        }
        let next = self.s.borrow_mut().take_out(id);
        match next {
            Some(t) => self.select(t),
            None => {
                self.refresh(true);
                self.layout(false);
            }
        }
        self.toast("Taken out of the split view");
    }

    // --- events from web views ---

    pub fn web_changed(self: &Rc<Self>, id: Id, key: &str) {
        let Some(l) = self.live(id) else { return };
        let w = &l.web;
        match key {
            // Out of sight, the bar only needs to know when loading starts and ends.
            "estimatedProgress" if unsafe { l.pane.superview() }.is_none() => {}
            "estimatedProgress" | "loading" => {
                let p = unsafe { w.estimatedProgress() };
                let on = unsafe { w.isLoading() };
                let full = l.clip.bounds().size.width;
                if on && l.bar.alphaValue() < 1.0 {
                    l.bar.setFrame(rect(0.0, 0.0, 0.0, 2.5));
                    l.bar.setAlphaValue(1.0);
                }
                let bar = l.bar.clone();
                animate(0.25, move || {
                    set_frame(&bar, rect(0.0, 0.0, full * p, 2.5), true);
                    set_alpha(&bar, if on { 1.0 } else { 0.0 }, true);
                }, || {});
                if key == "loading" {
                    self.refresh(false);
                    app().ext.tab_changed(self, id, WKWebExtensionTabChangedProperties::Loading);
                    // Going back within a page announces the address before it has changed.
                    self.web_changed(id, "URL");
                }
            }
            "title" => {
                let t = unsafe { w.title() }.map(|t| t.to_string()).unwrap_or_default();
                let u = {
                    let mut s = self.s.borrow_mut();
                    let Some(tab) = s.tab_mut(id) else { return };
                    if t.is_empty() || tab.title == t {
                        return;
                    }
                    tab.title = t.clone();
                    tab.url.clone()
                };
                if !self.private && l.kind == Kind::Web && l.failed.get() == 0 {
                    app().store.retitle(&u, &t);
                }
                self.refresh(false);
                app().ext.tab_changed(self, id, WKWebExtensionTabChangedProperties::Title);
            }
            "URL" => {
                let Some(u) = l.url() else { return };
                self.offer_extension(id, &l, &u);
                if let Some(g) = self.glance.borrow().as_ref().filter(|g| g.tab == id) {
                    g.name(&u);
                }
                {
                    let mut s = self.s.borrow_mut();
                    let Some(tab) = s.tab_mut(id) else { return };
                    if tab.url == u {
                        return;
                    }
                    tab.url = u;
                }
                self.refresh(false);
                app().ext.tab_changed(self, id, WKWebExtensionTabChangedProperties::URL);
            }
            _ => self.side.refresh_nav(self),
        }
    }

    /// A new page replaced the old one.
    pub fn committed(self: &Rc<Self>, id: Id) {
        let Some(l) = self.live(id) else { return };
        l.failed.set(l.failed.get().saturating_sub(1));
        l.dialogs.set(0);
        l.quiet.set(false);
        l.refused.set(0);
        crate::passkey::gone(id);
        l.framed.set(false);
        self.web_changed(id, "URL");
        let u = l.url().unwrap_or_default();
        let h = address::host(&u);
        if h.is_empty() {
            return;
        }
        let z = app().settings.borrow().zooms.get(h).copied();
        // Private windows record no zoom, so theirs lasts as long as the tab.
        if let Some(z) = z.or((!self.private).then_some(1.0)).filter(|z| *z != unsafe { l.web.pageZoom() }) {
            unsafe { l.web.setPageZoom(z) };
        }
    }

    pub fn page_loaded(self: &Rc<Self>, id: Id) {
        let Some(l) = self.live(id) else { return };
        if l.kind != Kind::Web {
            return;
        }
        let Some(u) = l.url() else { return };
        let title = unsafe { l.web.title() }.map(|t| t.to_string()).unwrap_or_default();
        if title.is_empty() {
            // Otherwise the previous page's title would stay.
            if let Some(t) = self.s.borrow_mut().tab_mut(id) {
                t.title.clear();
            }
            self.refresh(false);
        }
        if l.failed.get() > 0 {
            return;
        }
        if !self.private && u.starts_with("http") {
            app().store.visit(&u, &title);
        }
        let private = self.private;
        let page = u.clone();
        l.eval(
            "(()=>{const l=[...document.querySelectorAll('link[rel~=icon],link[rel=apple-touch-icon]')].filter(e=>!/svg/.test(e.type+e.href)&&!e.href.startsWith('data:'));const b=l.find(e=>/32|48|64/.test((e.sizes||'')+e.href))||l[l.length-1];return b?b.href:location.origin+'/favicon.ico'})()",
            move |r| {
                if let Some(i) = r {
                    app().fetch_icon(&page, &i, private)
                }
            },
        );
    }

    pub fn crashed(self: &Rc<Self>, id: Id) {
        let Some(l) = self.live(id) else { return };
        let again = l.crashed.get().is_some_and(|t| t.elapsed() < Duration::from_secs(15));
        l.crashed.set(Some(Instant::now()));
        if self.visible().contains(&id) && !again {
            self.toast("This page stopped working and was reloaded");
            unsafe { l.web.reload() };
        } else if self.visible().contains(&id) {
            // Trying again and again would only heat the Mac.
            let u = self.tab_url(id).or(l.url()).unwrap_or_default();
            web::show_error(&l, &u, "This page keeps crashing", "Brume stopped reloading it.");
        } else {
            self.sleep(id);
            self.refresh(false);
            self.layout(false);
        }
    }

    pub fn resync_rules(&self) {
        for (id, l) in self.lives() {
            if let Some(u) = self.tab_url(id) {
                // Drop the old list first: a new compilation replaces it.
                l.rules_on.set(false);
                unsafe { l.web.configuration().userContentController().removeAllContentRuleLists() };
                l.sync_rules(&u);
            }
        }
    }

    // --- sleeping ---

    pub fn visible(&self) -> Vec<Id> {
        let s = self.s.borrow();
        let mut v = match s.active() {
            Some(a) => s.split_of(a).map(|x| x.tabs.clone()).unwrap_or(vec![a]),
            None => vec![],
        };
        v.extend(self.glance.borrow().as_ref().map(|g| g.tab));
        v
    }

    pub fn check_sound(self: &Rc<Self>) {
        for (_, l) in self.lives() {
            let on = l.audible();
            if l.audio.replace(on) != on {
                self.refresh(false);
            }
        }
    }

    /// Puts tabs to sleep when unused for `mins`, or sooner when macOS reports memory pressure.
    pub fn sleep_idle(self: &Rc<Self>, mins: u64, pressure: i32) {
        for (_, l) in self.lives() {
            // "Back" still works in a tab left alone for a minute; the page just loads again.
            if unsafe { l.pane.superview() }.is_none() && l.seen.get().elapsed().as_secs() >= 60 && !l.trimmed.replace(true) && l.web.respondsToSelector(objc2::sel!(_clearBackForwardCache)) {
                let _: () = unsafe { msg_send![&l.web, _clearBackForwardCache] };
            }
        }
        if mins == 0 {
            return;
        }
        let limit = Duration::from_secs(match pressure {
            4.. => 15,
            2..4 => 60,
            _ => mins * 60,
        });
        let shown = self.visible();
        for (id, l) in self.lives() {
            if shown.contains(&id) {
                l.seen.set(Instant::now());
                continue;
            }
            let pinned = self.s.borrow().tab(id).is_some_and(|t| t.section != Section::Normal);
            if l.seen.get().elapsed() >= limit && (!pinned || pressure >= 4) && l.may_try() {
                self.try_sleep(id, false);
            }
        }
    }

    /// Sleeps a tab unless that would interrupt something: sound, a call, or typed text.
    pub fn try_sleep(self: &Rc<Self>, id: Id, told: bool) {
        let Some(l) = self.live(id) else { return };
        l.tried.set(Some(Instant::now()));
        let framed = l.framed.get();
        let busy = unsafe { l.web.cameraCaptureState() } != WKMediaCaptureState::None || unsafe { l.web.microphoneCaptureState() } != WKMediaCaptureState::None;
        if busy || l.audible() || unsafe { l.web.isLoading() } {
            if told {
                self.toast("This tab is playing, loading or in a call");
            }
            return;
        }
        let win = self.id;
        l.eval(
            web::BUSY,
            move |r| {
                let Some(w) = app().win(win) else { return };
                if w.visible().contains(&id) && !told {
                    return;
                }
                if framed || r.as_deref() == Some("dirty") {
                    if told {
                        w.toast("This tab has unsent text or a floating video, so it stays awake");
                    }
                    return;
                }
                if told && w.visible().contains(&id) {
                    let (old, ws) = (w.active(), w.s.borrow().ws);
                    w.s.borrow_mut().unsplit(id);
                    w.s.borrow_mut().replace_active(id);
                    w.sleep(id);
                    return w.after_switch(old, ws);
                }
                w.sleep(id);
                w.refresh(true);
            },
        );
    }

    // --- panes ---

    fn layout_panes(self: &Rc<Self>, a: CGSize, anim: bool) {
        let shown = {
            let s = self.s.borrow();
            match s.active() {
                Some(t) => s.split_of(t).cloned().unwrap_or(crate::model::Split { tabs: vec![t], weights: vec![1.0], stacked: false }),
                None => crate::model::Split { tabs: vec![], weights: vec![], stacked: false },
            }
        };
        let g = self.glance.borrow().as_ref().map(|g| g.tab);
        for (id, l) in self.lives() {
            if !shown.tabs.contains(&id) && Some(id) != g && unsafe { l.pane.superview() }.is_some() {
                l.seen.set(Instant::now());
                l.pane.removeFromSuperview();
            }
        }
        for d in self.dividers.borrow_mut().drain(..).chain(self.grips.borrow_mut().drain(..)) {
            d.removeFromSuperview();
        }
        self.empty.setHidden(!shown.tabs.is_empty());
        let n = shown.tabs.len();
        if n == 0 {
            return;
        }
        let total: f64 = shown.weights.iter().sum();
        let len = (if shown.stacked { a.height } else { a.width }) - GAP * (n as f64 - 1.0);
        let mut at = 0.0;
        let active = self.active();
        for (i, id) in shown.tabs.iter().enumerate() {
            let size = len * shown.weights[i] / total;
            let r = if shown.stacked { rect(0.0, at, a.width, size) } else { rect(at, 0.0, size, a.height) };
            let was = self.live(*id).is_some();
            if let Some(l) = self.wake(*id) {
                let new = unsafe { l.pane.superview() }.is_none();
                if new {
                    self.area.addSubview(&l.pane);
                    l.trimmed.set(false);
                }
                set_frame(&l.pane, r, anim && !new);
                size_live(&l, r.size, anim && !new);
                let ring = layer(&l.clip);
                let c = self.s.borrow().cur_ws().color;
                ring.setBorderWidth(if n > 1 && Some(*id) == active { 2.0 } else { 0.0 });
                ring.setBorderColor(Some(&rgba(accent(c).0, 0.9).CGColor()));
                if n > 1 {
                    let g = crate::sidebar::grip(self.id, *id);
                    g.setFrameOrigin(CGPoint::new((l.clip.bounds().size.width - g.frame().size.width) / 2.0, 5.0));
                    g.setAutoresizingMask(NSAutoresizingMaskOptions::ViewMinXMargin | NSAutoresizingMaskOptions::ViewMaxXMargin);
                    l.clip.addSubview(&g);
                    self.grips.borrow_mut().push(g);
                }
                if new {
                    l.pane.setAlphaValue(0.0);
                    let p = l.pane.clone();
                    // A page that is ready should not make anyone wait for its fade.
                    animate(if was { 0.08 } else { 0.16 }, move || set_alpha(&p, 1.0, true), || {});
                }
            }
            at += size + GAP;
            if i + 1 < n {
                let d = Pan::new(if shown.stacked { rect(0.0, at - GAP, a.width, GAP) } else { rect(at - GAP, 0.0, GAP, a.height) });
                let (win, first, stacked) = (self.id, shown.tabs[0], shown.stacked);
                let _ = d.ivars().on_drag.set(Box::new(move |dx, dy| {
                    let Some(w) = app().win(win) else { return };
                    {
                        let mut s = w.s.borrow_mut();
                        // The split may have shrunk since this divider was made.
                        let Some(sp) = s.splits.iter_mut().find(|s| s.tabs[0] == first && s.weights.len() > i + 1) else { return };
                        let sum: f64 = sp.weights.iter().sum();
                        let delta = (if stacked { dy } else { dx }) / len * sum;
                        let min = sum * 0.12;
                        // Rounding can cross these bounds when both panes are at the minimum, and clamp() panics on that.
                        let delta = delta.min(sp.weights[i + 1] - min).max(min - sp.weights[i]);
                        sp.weights[i] += delta;
                        sp.weights[i + 1] -= delta;
                    }
                    w.resize_split();
                    app().touch();
                }));
                self.area.addSubview(&d);
                self.dividers.borrow_mut().push(d);
            }
        }
    }

    /// Moves panes during a divider drag without rebuilding the divider being dragged.
    fn resize_split(self: &Rc<Self>) {
        let Some(sp) = self.active().and_then(|a| self.s.borrow().split_of(a).cloned()) else { return };
        let a = self.area.bounds().size;
        let total: f64 = sp.weights.iter().sum();
        let len = (if sp.stacked { a.height } else { a.width }) - GAP * (sp.tabs.len() as f64 - 1.0);
        let div = self.dividers.borrow().clone();
        let mut at = 0.0;
        for (i, id) in sp.tabs.iter().enumerate() {
            let size = len * sp.weights[i] / total;
            let r = if sp.stacked { rect(0.0, at, a.width, size) } else { rect(at, 0.0, size, a.height) };
            if let Some(l) = self.live(*id) {
                l.pane.setFrame(r);
                size_live(&l, r.size, false);
            }
            at += size + GAP;
            if let Some(d) = div.get(i) {
                d.setFrame(if sp.stacked { rect(0.0, at - GAP, a.width, GAP) } else { rect(at - GAP, 0.0, GAP, a.height) });
            }
        }
    }

    /// Clicking in a split pane makes it the active one.
    pub fn pane_clicked(self: &Rc<Self>, p: CGPoint) {
        let shown = self.visible();
        if shown.len() < 2 || self.glance.borrow().is_some() || !self.bar.shade.isHidden() {
            return;
        }
        if let Some(id) = self.pane_at(p).filter(|id| Some(*id) != self.active()) {
            self.select(id);
        }
    }
    /// The page at a point of the window.
    pub fn pane_at(&self, p: CGPoint) -> Option<Id> {
        self.visible().into_iter().find(|id| {
            let Some(l) = self.live(*id) else { return false };
            let (q, b) = (l.pane.convertPoint_fromView(p, None), l.pane.bounds().size);
            q.x >= 0.0 && q.y >= 0.0 && q.x < b.width && q.y < b.height
        })
    }

    // --- glance ---

    pub fn glance(self: &Rc<Self>, u: &str) {
        self.close_glance(false);
        let id = self.s.borrow_mut().new_id();
        let Some(l) = self.add_live(id, u) else { return };
        l.load(u);
        let b = self.root.bounds().size;
        let shade = Pan::new(rect(0.0, 0.0, b.width, b.height));
        fill(&shade, Some(&white(0.0, 0.35)));
        shade.setAlphaValue(0.0);
        let win = self.id;
        let _ = shade.ivars().on_click.set(Box::new(move || if let Some(w) = app().win(win) { w.close_glance(true) }));
        let to = self.glance_rect();
        let m = self.root.convertPoint_fromView(self.ns.mouseLocationOutsideOfEventStream(), None);
        let from = rect(m.x - to.size.width * 0.15, m.y - to.size.height * 0.15, to.size.width * 0.3, to.size.height * 0.3);
        let tools = Pan::new(rect(0.0, 0.0, 34.0, 108.0));
        layer(&tools).setCornerRadius(10.0);
        fill(&tools, Some(&NSColor::windowBackgroundColor()));
        let acts: [(&str, &str, fn(&Rc<Win>)); 3] = [
            ("xmark", "Close preview", |w| w.close_glance(true)),
            ("arrow.up.left.and.arrow.down.right", "Open as tab", |w| w.keep_glance(false)),
            ("rectangle.split.2x1", "Open in split view", |w| w.keep_glance(true)),
        ];
        for (i, (sym, tip, f)) in acts.into_iter().enumerate() {
            let btn = Btn::new(sym, 12.0, tip, move || if let Some(w) = app().win(win) { f(&w) });
            btn.setFrame(rect(3.0, 6.0 + 34.0 * i as f64, 28.0, 28.0));
            tools.addSubview(&btn);
        }
        let site = Btn::new("", 11.0, "Site in this preview", || {});
        let g = Glance { tab: id, shade: shade.clone(), tools: tools.clone(), site: site.clone(), from };
        g.name(u);
        site.setFrame(rect(to.origin.x, to.origin.y - 30.0, 320f64.min(to.size.width), 24.0));
        let site_back = Pan::new(site.frame());
        layer(&site_back).setCornerRadius(7.0);
        fill(&site_back, Some(&NSColor::windowBackgroundColor()));
        shade.addSubview(&site_back);
        shade.addSubview(&site);
        tools.setFrameOrigin(CGPoint::new(to.origin.x + to.size.width + 8.0, to.origin.y));
        self.root.addSubview_positioned_relativeTo(&shade, NSWindowOrderingMode::Below, Some(&self.bar.shade));
        l.pane.setFrame(from);
        size_live(&l, from.size, false);
        l.pane.setAlphaValue(0.0);
        self.root.addSubview_positioned_relativeTo(&l.pane, NSWindowOrderingMode::Below, Some(&self.bar.shade));
        shade.addSubview(&tools);
        *self.glance.borrow_mut() = Some(g);
        animate(0.32, move || {
            set_alpha(&shade, 1.0, true);
            set_alpha(&l.pane, 1.0, true);
            set_frame(&l.pane, to, true);
            size_live(&l, to.size, true);
        }, || {});
    }

    fn glance_rect(&self) -> CGRect {
        let a = self.area.frame();
        let w = (a.size.width * 0.82).min(1200.0);
        rect(a.origin.x + (a.size.width - w) / 2.0, a.origin.y + 38.0, w, a.size.height - 62.0)
    }

    pub fn close_glance(self: &Rc<Self>, anim: bool) {
        let Some(g) = self.glance.borrow_mut().take() else { return };
        let Some(l) = self.live(g.tab) else { return g.shade.removeFromSuperview() };
        self.lives.borrow_mut().remove(&g.tab);
        if !anim {
            l.detach();
            return g.shade.removeFromSuperview();
        }
        let (l2, shade, shade2) = (l.clone(), g.shade.clone(), g.shade.clone());
        animate(0.2, move || {
            set_alpha(&shade, 0.0, true);
            set_alpha(&l.pane, 0.0, true);
            set_frame(&l.pane, g.from, true);
        }, move || {
            l2.detach();
            shade2.removeFromSuperview();
        });
    }

    /// Turns the preview into a real tab without reloading it.
    fn keep_glance(self: &Rc<Self>, split: bool) {
        let Some(g) = self.glance.borrow_mut().take() else { return };
        let (shade, base) = (g.shade.clone(), self.active());
        g.tools.removeFromSuperview();
        g.site.removeFromSuperview();
        animate(0.2, move || set_alpha(&shade, 0.0, true), move || g.shade.removeFromSuperview());
        let Some(l) = self.live(g.tab) else { return };
        l.pane.removeFromSuperview();
        l.pane.setAlphaValue(1.0);
        let u = l.url().or(unsafe { l.web.URL() }.map(|u| url_str(&u))).unwrap_or_default();
        let t = unsafe { l.web.title() }.map(|t| t.to_string()).unwrap_or_default();
        {
            let mut s = self.s.borrow_mut();
            let ws = s.ws;
            let tmp = s.add_tab(&u, ws, base);
            let tab = s.tab_mut(tmp).unwrap();
            // The running view already goes by the preview's id.
            tab.id = g.tab;
            tab.title = t;
        }
        app().ext.tab_opened(self, g.tab);
        match base.filter(|_| split) {
            Some(b) => self.split(b, g.tab, None),
            None => self.select(g.tab),
        }
    }

    // --- compact mode, toast, zoom ---

    pub fn toggle_compact(self: &Rc<Self>) {
        self.compact.set(!self.compact.get());
        self.reveal.set(false);
        app().settings.borrow_mut().compact = self.compact.get();
        app().save_settings();
        self.animate_layout();
    }
    /// Slides the floating sidebar in or out from the keyboard.
    pub fn toggle_reveal(self: &Rc<Self>) {
        if !self.compact.get() {
            return self.toast("This works in compact mode (\u{2318}S)");
        }
        self.reveal.set(!self.reveal.get());
        self.animate_layout();
    }
    /// The store page's script puts "Add to Brume" in the page. Should the store change its layout,
    /// a floating button takes over.
    fn offer_extension(&self, id: Id, l: &Live, u: &str) {
        if let Some(b) = l.add.take() {
            b.removeFromSuperview();
        }
        if crate::address::store_extension(u).is_none() {
            return;
        }
        let (win, u) = (self.id, u.to_string());
        later(4.0, move || {
            let Some(l) = app().win(win).and_then(|w| w.live(id)).filter(|l| l.url().as_deref() == Some(&*u)) else { return };
            l.eval("[...document.querySelectorAll('button')].some(b=>b.brume&&b.offsetWidth)?'yes':''", move |r| {
                let Some(l) = app().win(win).and_then(|w| w.live(id)) else { return };
                if r.as_deref() == Some("yes") || l.add.borrow().is_some() || l.url().is_none_or(|u| crate::address::store_extension(&u).is_none()) {
                    return;
                }
                let b = pill("puzzlepiece.extension.fill", "Add this extension to Brume", "Add to Brume", ADD, move || if let Some(w) = app().win(win) { w.add_from_store(id) });
                let s = l.clip.bounds().size;
                b.setFrameOrigin(CGPoint::new((s.width - ADD.0) / 2.0, s.height - ADD.1 - 24.0));
                b.setAutoresizingMask(NSAutoresizingMaskOptions::ViewMinXMargin | NSAutoresizingMaskOptions::ViewMaxXMargin | NSAutoresizingMaskOptions::ViewMinYMargin);
                l.clip.addSubview(&b);
                l.add.replace(Some(b));
            });
        });
    }
    pub fn add_from_store(&self, id: Id) {
        let Some(l) = self.live(id) else { return };
        let page = l.url().unwrap_or_default();
        let Some(ext) = crate::address::store_extension(&page).map(str::to_string) else { return };
        let Some(u) = url(&crate::address::store_package(&ext)) else { return };
        if l.adding.replace(true) {
            return;
        }
        self.toast("Getting the extension\u{2026}");
        let win = self.id;
        fetch(&u, 200_000_000, move |bytes| {
            l.adding.set(false);
            let Some(w) = app().win(win) else { return };
            let file = std::env::temp_dir().join(format!("brume-{ext}.crx"));
            match bytes {
                Some(bytes) if std::fs::write(&file, &bytes).is_ok() => {
                    // Keeps its own copy.
                    app().ext.offer_install(&w, file.clone(), "the Chrome Web Store");
                    let _ = std::fs::remove_file(&file);
                }
                _ => w.toast("The store did not send this extension"),
            }
        });
    }
    /// Shows or hides the password offer. `at` is the left and bottom of the sign-in field in its frame,
    /// then 1 in the main frame.
    pub fn offer_password(&self, id: Id, at: Option<[f64; 3]>) {
        let n = self.offer_n.get() + 1;
        let l = self.live(id).filter(|l| self.focused_live().is_some_and(|f| Rc::ptr_eq(&f, l)));
        let Some((l, [x, y, main])) = l.zip(at).filter(|_| app().settings.borrow().offer_passwords) else {
            // Another tab's field losing the cursor must not take away this one's offer.
            let there = |l: &Rc<Live>| unsafe { self.offer.superview() }.is_none_or(|p| std::ptr::eq(&*p, &**l.clip as &NSView));
            if self.live(id).is_none_or(|l| there(&l)) {
                self.offer_n.set(n);
                self.offer.removeFromSuperview();
            }
            return;
        };
        self.offer_n.set(n);
        if main == 1.0 {
            return self.place_offer(&l, x, y);
        }
        // Only the page around it knows where an embedded frame is.
        // ponytail: one level; a frame inside a frame is placed from the outer one's corner.
        let win = self.id;
        l.eval("{const e=document.activeElement,r=e.getBoundingClientRect();e.tagName=='IFRAME'?[r.left,r.top,0].join():''}", move |r| {
            let Some(w) = app().win(win).filter(|w| w.offer_n.get() == n) else { return };
            if let Some((l, [fx, fy, _])) = w.live(id).zip(r.and_then(|r| crate::web::field_at(&r))) {
                w.place_offer(&l, fx + x, fy + y);
            }
        });
    }
    fn place_offer(&self, l: &Live, x: f64, y: f64) {
        let b = l.clip.bounds().size;
        let z = unsafe { l.web.pageZoom() * l.web.magnification() };
        let (x, y) = (x * z, y * z + 6.0);
        if y < 0.0 || y > b.height {
            return self.offer.removeFromSuperview();
        }
        self.offer.setFrameOrigin(CGPoint::new(x.min(b.width - OFFER.0 - 8.0).max(8.0), y.min(b.height - OFFER.1 - 8.0)));
        if unsafe { self.offer.superview() }.is_none_or(|v| !std::ptr::eq(&*v, &**l.clip as &NSView)) {
            l.clip.addSubview(&self.offer);
        }
    }
    /// Opens the system's own password picker, which types into the field in use.
    pub fn fill_password(&self) {
        let Some(l) = self.focused_live() else { return };
        self.ns.makeFirstResponder(Some(&l.web));
        let a = NSApplication::sharedApplication(mtm());
        let s = objc2::sel!(_handleInsertFromPasswordsCommand:);
        // Not in Apple's documentation, so older or newer systems may lack it.
        if !a.respondsToSelector(s) || !unsafe { a.sendAction_to_from(s, None, None) } {
            self.toast("Password filling is not available on this Mac");
        }
    }
    /// Floats the playing video over other windows, or puts it back.
    pub fn picture_in_picture(&self) {
        let Some(l) = self.focused_live() else { return };
        let win = self.id;
        l.eval(
            "(()=>{const a=[...document.querySelectorAll('video')].filter(v=>v.readyState>1&&!v.disablePictureInPicture);const v=a.find(v=>!v.paused)||a.sort((x,y)=>y.clientWidth*y.clientHeight-x.clientWidth*x.clientHeight)[0];if(!v)return'none';v.webkitSetPresentationMode(v.webkitPresentationMode=='picture-in-picture'?'inline':'picture-in-picture');return'ok'})()",
            move |r| if r.as_deref() != Some("ok") && let Some(w) = app().win(win) { w.toast("No video to show in Picture in Picture") },
        );
    }
    pub fn animate_layout(self: &Rc<Self>) {
        let (a, b) = (self.clone(), self.id);
        animate(0.35, move || a.layout(true), move || if let Some(w) = app().win(b) {
            w.place_lights();
            for l in w.visible().into_iter().filter_map(|id| w.live(id)) {
                set_frame(&l.web, l.clip.bounds(), false);
            }
        });
    }
    /// Shows what compact mode hides when the pointer touches the edge it is on.
    pub fn mouse_at(self: &Rc<Self>, p: CGPoint) {
        if !self.compact.get() {
            return;
        }
        let k = self.look();
        let p = self.root.convertPoint_fromView(p, None);
        let want = reveals(k, (p.x, p.y));
        if want != k.reveal {
            self.reveal.set(want);
            self.animate_layout();
        }
    }

    pub fn toast(&self, t: &str) {
        self.toast_text.setStringValue(&ns(t));
        announce(&self.ns, t);
        self.toast_text.sizeToFit();
        self.place_toast();
        let n = self.toast_n.get() + 1;
        self.toast_n.set(n);
        self.toast.setHidden(false);
        let (v, id) = (self.toast.clone(), self.id);
        animate(0.18, move || set_alpha(&v, 1.0, true), || {});
        later(2.2, move || {
            if let Some(w) = app().win(id).filter(|w| w.toast_n.get() == n) {
                let v = w.toast.clone();
                // Invisible is not enough: it would still catch clicks meant for the page.
                animate(0.3, move || set_alpha(&v, 0.0, true), move || if let Some(w) = app().win(id).filter(|w| w.toast_n.get() == n) { w.toast.setHidden(true) });
            }
        });
    }
    fn place_toast(&self) {
        let t = self.toast_text.frame().size;
        let b = self.root.bounds().size;
        let w = (t.width + 32.0).min(b.width - 40.0);
        self.toast.setFrame(rect((b.width - w) / 2.0, b.height - 62.0, w, 34.0));
        self.toast_text.setFrame(rect(16.0, 8.5, w - 32.0, 17.0));
    }

    pub fn zoom(&self, step: Option<f64>) {
        let Some(l) = self.focused_live() else { return };
        let z = match step {
            Some(s) => (unsafe { l.web.pageZoom() } * s).clamp(0.3, 4.0),
            None => 1.0,
        };
        // Steps up and back down can miss 100% by a rounding error.
        let z = if (z - 1.0).abs() < 0.01 { 1.0 } else { z };
        unsafe { l.web.setPageZoom(z) };
        let u = l.url().unwrap_or_default();
        let h = address::host(&u);
        if !self.private && !h.is_empty() {
            {
                let mut s = app().settings.borrow_mut();
                if z == 1.0 { s.zooms.remove(h); } else { s.zooms.insert(h.into(), z); }
            }
            app().save_settings();
        }
        self.toast(&format!("Zoom {}%", (z * 100.0).round()));
    }

    pub fn toggle_bookmark(self: &Rc<Self>) {
        if let Some(a) = self.active() {
            self.bookmark(a)
        }
    }
    pub fn bookmark(self: &Rc<Self>, id: Id) {
        let Some((u, t)) = self.s.borrow().tab(id).map(|t| (t.url.clone(), t.label().to_string())) else { return };
        if !u.starts_with("http") {
            return;
        }
        let on = !app().store.is_bookmarked(&u);
        app().store.bookmark(&u, &t, on);
        self.toast(if on { "Bookmarked" } else { "Bookmark removed" });
        self.refresh(false);
    }

    pub fn toggle_ads_here(self: &Rc<Self>) {
        let Some(id) = self.active() else { return };
        let Some(u) = self.tab_url(id) else { return };
        let h = address::host(&u).to_string();
        if h.is_empty() {
            return;
        }
        let off = app().blocks_ads(&u);
        // A private window leaves no trace: its choice lasts until Brume quits.
        app().private_exceptions.borrow_mut().retain(|e| *e != h);
        if self.private {
            if off { app().private_exceptions.borrow_mut().push(h.clone()) }
        } else {
            {
                let mut s = app().settings.borrow_mut();
                s.ad_exceptions.retain(|e| *e != h);
                if off { s.ad_exceptions.push(h.clone()) }
            }
            app().save_settings();
        }
        if let Some(l) = self.live(id) {
            l.sync_rules(&u);
            unsafe { l.web.reload() };
        }
        self.toast(&format!("Ad blocking {} on {h}", if off { "off" } else { "on" }));
    }

    pub fn clear_site_data(self: &Rc<Self>) {
        let Some(id) = self.active() else { return };
        let Some((u, ws)) = self.s.borrow().tab(id).map(|t| (t.url.clone(), t.ws)) else { return };
        let h = address::host(&u).to_string();
        let ds = self.data_store(ws);
        let win = self.id;
        ask(&self.ns, &format!("Clear cookies and data for {}?", address::pretty(&u)), "You will be signed out of this site.", &["Clear", "Cancel"], None, move |i, _| {
            if i != 0 { return }
            let (ds2, h) = (ds.clone(), h.clone());
            let types = unsafe { WKWebsiteDataStore::allWebsiteDataTypes(mtm()) };
            let t2 = types.clone();
            let b = RcBlock::new(move |r: std::ptr::NonNull<NSArray<WKWebsiteDataRecord>>| {
                let all = unsafe { r.as_ref() };
                let mine: Vec<_> = all.iter().filter(|r| {
                    let n = unsafe { r.displayName() }.to_string();
                    h == n || h.ends_with(&format!(".{n}"))
                }).collect();
                let done = RcBlock::new(move || if let Some(w) = app().win(win) {
                    w.toast("Site data cleared");
                    if let Some(l) = w.active_live() { unsafe { l.web.reload() }; }
                });
                unsafe { ds2.removeDataOfTypes_forDataRecords_completionHandler(&t2, &NSArray::from_retained_slice(&mine), &done) };
            });
            unsafe { ds.fetchDataRecordsOfTypes_completionHandler(&types, &b) };
        });
    }

    pub fn refresh_downloads(self: &Rc<Self>) {
        self.side.refresh_downloads();
        self.dls.refresh(self);
    }

    pub fn print(&self) {
        let Some(l) = self.active_live() else { return };
        let op = unsafe { l.web.printOperationWithPrintInfo(&NSPrintInfo::sharedPrintInfo()) };
        // WebKit lays the page out in this view, which starts out empty.
        if let Some(v) = op.view() {
            v.setFrame(l.web.bounds());
        }
        unsafe { op.runOperationModalForWindow_delegate_didRunSelector_contextInfo(&self.ns, None, None, std::ptr::null_mut()) };
    }
}

fn app_compact() -> bool {
    app().settings.borrow().compact
}

fn size_live(l: &Live, s: CGSize, anim: bool) {
    set_frame(&l.clip, rect(0.0, 0.0, s.width, s.height), anim);
    shadow_path(&l.pane, s, app().settings.borrow().corners, anim);
    if anim {
        // The page is laid out once, large enough for both ends, instead of on every frame.
        // `animate_layout` trims it to size when the clip around it has arrived.
        let o = l.web.frame().size;
        at_once(|| l.web.setFrame(rect(0.0, 0.0, o.width.max(s.width), o.height.max(s.height))));
    } else {
        set_frame(&l.web, rect(0.0, 0.0, s.width, s.height), false);
    }
}

/// Whether the hidden parts should show with the pointer at `p`: at their edge, then until it moves away.
fn reveals(k: Look, p: (f64, f64)) -> bool {
    if k.reveal {
        let g = geo(k);
        let near = |r: CGRect| p.0 > r.origin.x - 28.0 && p.0 < r.origin.x + r.size.width + 28.0 && p.1 > r.origin.y - 28.0 && p.1 < r.origin.y + r.size.height + 28.0;
        // Up to the window's edge, where the pointer that opened it still is.
        let above = |r: CGRect| p.1 < r.origin.y + r.size.height + 28.0;
        return k.hide.0 && if k.tabs == 2 { above(g.tabs) } else { near(g.tabs) } || k.hide.1 && above(g.bar);
    }
    let top = k.hide.1 || k.hide.0 && k.tabs == 2;
    top && p.1 <= 5.0 || k.hide.0 && (k.tabs == 0 && p.0 <= 5.0 || k.tabs == 1 && p.0 >= k.size.0 - 5.0)
}

/// Core Graphics colours are valid Objective-C objects, which is what the gradient expects.
fn cg_any(c: &CGColor) -> Retained<AnyObject> {
    unsafe { Retained::retain(c as *const CGColor as *mut AnyObject).unwrap() }
}

impl Glance {
    fn name(&self, u: &str) {
        self.site.set_symbol(if u.starts_with("https:") { "lock.fill" } else if u.starts_with("http:") { "lock.open.fill" } else { "globe" }, 10.0);
        self.site.set_text(&address::pretty(u));
        self.site.setAccessibilityLabel(Some(&ns(&format!("Preview of {}", address::pretty(u)))));
    }
}

impl Live {
    /// The address of the page shown. `URL()` already names the next page while that one still loads,
    /// which would put a trusted name over another site's page.
    pub fn url(&self) -> Option<String> {
        let s = objc2::sel!(_committedURL);
        let u: Option<Retained<NSURL>> = if self.web.respondsToSelector(s) { unsafe { msg_send![&self.web, _committedURL] } } else { unsafe { self.web.URL() } };
        u.map(|u| url_str(&u)).filter(|u| !u.is_empty())
    }
    /// The process drawing this page, or 0.
    pub fn pid(&self) -> i32 {
        let has = self.web.respondsToSelector(objc2::sel!(_webProcessIdentifier));
        if has { unsafe { msg_send![&self.web, _webProcessIdentifier] } } else { 0 }
    }
    /// Asking a page whether it can sleep wakes it, so a tab that refused is left alone for a minute.
    pub fn may_try(&self) -> bool {
        self.tried.get().is_none_or(|t| t.elapsed().as_secs() >= 60)
    }
    /// Whether the tab is making sound. WebKit's public playback state also counts muted videos,
    /// which would keep half the news sites awake, so this asks its private property when it is there.
    pub fn audible(&self) -> bool {
        let has: bool = unsafe { msg_send![&self.web, respondsToSelector: objc2::sel!(_isPlayingAudio)] };
        has && unsafe { msg_send![&self.web, _isPlayingAudio] }
    }

    /// Runs a script in a world the page cannot see. `done` gets the result if it is text.
    pub fn eval(&self, js: &str, done: impl Fn(Option<String>) + 'static) {
        let b = RcBlock::new(move |r: *mut AnyObject, _e: *mut NSError| {
            done(unsafe { r.as_ref() }.and_then(|r| r.downcast_ref::<NSString>()).map(|s| s.to_string()));
        });
        unsafe { self.web.evaluateJavaScript_inFrame_inContentWorld_completionHandler(&ns(js), None, &WKContentWorld::defaultClientWorld(mtm()), Some(&b)) };
    }
}


#[cfg(test)]
mod tests {
    use super::*;

    /// Every layout: nothing that shows overlaps the page unless it floats, and nothing leaves the window.
    #[test]
    fn parts_fit() {
        let on = |a: CGRect, b: CGRect| a.origin.x + a.size.width > b.origin.x + 0.1 && b.origin.x + b.size.width > a.origin.x + 0.1 && a.origin.y + a.size.height > b.origin.y + 0.1 && b.origin.y + b.size.height > a.origin.y + 0.1;
        for n in 0..3 * 2 * 2 * 4 * 2 * 3 {
            let (tabs, n) = ((n % 3) as u8, n / 3);
            let (top, n) = (n % 2 == 1, n / 2);
            let (narrow, n) = (n % 2 == 1 && tabs != 2, n / 2);
            let bar = top || narrow || tabs == 2;
            let (hide, n) = ((n % 2 == 1 && (bar || n % 4 < 2), n % 4 > 1 && bar), n / 4);
            let (reveal, n) = (n % 2 == 1, n / 2);
            let k = Look { size: (900.0, 600.0), tabs, bar, narrow, hide, reveal, side: if narrow { NARROW } else { 240.0 }, margin: [0.0, 8.0, 14.0][n] };
            let g = geo(k);
            let what = format!("tabs {tabs} bar {bar} narrow {narrow} hide {hide:?} reveal {reveal} margin {}", k.margin);
            let win = rect(0.0, 0.0, 900.0, 600.0);
            assert!(g.page.origin.x >= 0.0 && g.page.origin.x + g.page.size.width <= 900.0 && g.page.origin.y + g.page.size.height <= 600.0, "{what}");
            assert!(g.page.size.width >= 600.0 && g.page.size.height > 480.0, "{what}");
            assert_eq!(on(g.tabs, g.page), hide.0 && reveal, "tabs, {what}");
            assert!(!bar || on(g.bar, g.page) == (hide.1 && reveal), "bar, {what}");
            assert!(!bar || !on(g.bar, g.tabs) || !on(g.tabs, win), "bar on tabs, {what}");
            assert_eq!(on(g.tabs, win), !hide.0 || reveal, "{what}");
            // The window buttons go with a part that exists, and return with the pointer.
            assert!(bar || g.lights == Lights::Tabs, "{what}");
            if hide.0 || hide.1 {
                let shut = Look { reveal: false, ..k };
                assert!(!reveals(shut, (450.0, 300.0)), "{what}");
                let edge = if hide.1 || tabs == 2 { (450.0, 1.0) } else if tabs == 0 { (1.0, 300.0) } else { (899.0, 300.0) };
                assert!(reveals(shut, edge), "{what}");
                assert!(reveals(Look { reveal: true, ..k }, edge), "stays open at the edge, {what}");
            }
        }
    }
}
