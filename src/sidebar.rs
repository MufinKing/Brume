//! The vertical tab bar: navigation, address pill, essentials, one page of tabs per workspace.
use crate::address;
use crate::app::app;
use crate::model::{Folder, Id, Section, Session, Tab};
use crate::util::*;
use crate::views::{Btn, Pan, Row, RowData, RowEvents};
use crate::win::{Lights, Win};
use objc2::DefinedClass;
use objc2::rc::Retained;
use objc2_app_kit::*;
use objc2_core_foundation::{CGPoint, CGSize};
use objc2_foundation::*;
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

const PAD: f64 = 8.0;
/// Height of a tab, a pinned tab's width and an open folder's name when tabs are on top.
const CHIP: f64 = 30.0;
const PIN: f64 = 36.0;

/// Height of a tab in the sidebar.
fn row() -> f64 {
    app().settings.borrow().row
}
fn on_top() -> bool {
    app().settings.borrow().tabs == 2
}
fn narrow() -> bool {
    app().settings.borrow().narrow()
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
enum Key {
    Tab(Id),
    Folder(Id),
    Title(Id),
}

struct Page {
    scroll: Retained<NSScrollView>,
    doc: Retained<Pan>,
    new: Retained<Btn>,
    clear: Retained<Btn>,
    line: Retained<Pan>,
}

pub struct Sidebar {
    win: u64,
    pub pan: Retained<Pan>,
    /// The bar above the page, which holds the address and buttons when that setting is on.
    pub top: Retained<Pan>,
    back_drop: Retained<NSVisualEffectView>,
    top_drop: Retained<NSVisualEffectView>,
    back: Retained<Btn>,
    fwd: Retained<Btn>,
    reload: Retained<Btn>,
    toggle: Retained<Btn>,
    pill: Retained<Btn>,
    site: Retained<Btn>,
    pass: Retained<Btn>,
    exts: Retained<Pan>,
    ext_btns: RefCell<Vec<(String, Retained<Btn>)>>,
    ess: Retained<Pan>,
    clip: Retained<Pan>,
    pages: RefCell<HashMap<Id, Page>>,
    rows: RefCell<HashMap<Key, Retained<Row>>>,
    bottom: Retained<Pan>,
    dl: Retained<Btn>,
    dots: RefCell<Vec<(Id, String, Retained<Btn>)>>,
    add: Retained<Btn>,
    grip: Retained<Pan>,
    mark: Retained<Pan>,
    /// The tab last scrolled to, when tabs are on top.
    at: Cell<Option<Id>>,
    swipe: Cell<f64>,
    swiping: Cell<bool>,
}

struct Ev {
    win: u64,
    key: Key,
}

enum Drop {
    Place { section: Section, folder: Option<Id>, before: Option<Id> },
    Split { base: Id, stacked: bool, before: bool },
}

pub fn with(win: u64, f: impl FnOnce(&Rc<Win>)) {
    if let Some(w) = app().win(win) {
        f(&w)
    }
}

impl RowEvents for Ev {
    fn click(&self) {
        with(self.win, |w| match self.key {
            Key::Tab(id) => w.select(id),
            Key::Folder(id) => {
                if let Some(f) = w.s.borrow_mut().folders.iter_mut().find(|f| f.id == id) {
                    f.open = !f.open
                }
                w.refresh(true)
            }
            Key::Title(_) => {}
        })
    }
    fn double(&self) {
        with(self.win, |w| match self.key {
            Key::Tab(id) => rename_tab(w, id),
            Key::Folder(id) => rename_folder(w, id),
            Key::Title(id) => rename_ws(w, id),
        })
    }
    fn close(&self) {
        if let Key::Tab(id) = self.key {
            with(self.win, |w| w.close_tab(id, false))
        }
    }
    fn audio(&self) {
        if let Key::Tab(id) = self.key {
            with(self.win, |w| {
                if let Some(l) = w.live(id) {
                    unsafe { l.web.pauseAllMediaPlaybackWithCompletionHandler(None) };
                    l.audio.set(false);
                    w.refresh(false)
                }
            })
        }
    }
    fn menu(&self) -> Option<Retained<NSMenu>> {
        let w = app().win(self.win)?;
        Some(match self.key {
            Key::Tab(id) => tab_menu(&w, id),
            Key::Folder(id) => folder_menu(&w, id),
            Key::Title(id) => ws_menu(&w, id),
        })
    }
    fn draggable(&self) -> bool {
        matches!(self.key, Key::Tab(_))
    }
    fn drag(&self, p: CGPoint) {
        if let Key::Tab(id) = self.key {
            with(self.win, |w| w.side.show_drop(w, id, p))
        }
    }
    fn dropped(&self, p: CGPoint) {
        if let Key::Tab(id) = self.key {
            with(self.win, |w| w.side.finish_drop(w, id, p))
        }
    }
}

/// The handle on a page of a split.
struct Grip(u64, Id);
impl RowEvents for Grip {
    fn click(&self) {
        if let Some(m) = self.menu() {
            m.popUpMenuPositioningItem_atLocation_inView(None, NSEvent::mouseLocation(), None);
        }
    }
    fn close(&self) {}
    fn audio(&self) {}
    fn menu(&self) -> Option<Retained<NSMenu>> {
        let (m, win, id) = (menu(""), self.0, self.1);
        m.addItem(&plain("Take Out of Split", on(win, id, |w, id| w.take_out(id))));
        m.addItem(&plain("Rotate Split", on(win, id, rotate)));
        m.addItem(&NSMenuItem::separatorItem(mtm()));
        m.addItem(&plain("Close Tab", on(win, id, |w, id| w.close_tab(id, false))));
        Some(m)
    }
    fn draggable(&self) -> bool {
        true
    }
    fn drag(&self, p: CGPoint) {
        with(self.0, |w| {
            // In compact mode, the tabs come out to be dropped on.
            w.mouse_at(p);
            w.side.show_drop(w, self.1, p)
        })
    }
    fn dropped(&self, p: CGPoint) {
        with(self.0, |w| {
            w.side.finish_drop(w, self.1, p);
            // Puts the handle back where it was.
            w.layout(false)
        })
    }
}
pub fn grip(win: u64, id: Id) -> Retained<Pan> {
    let v = Pan::new(rect(0.0, 0.0, 46.0, 18.0));
    v.ivars().fixed.set(true);
    layer(&v).setCornerRadius(9.0);
    fill(&v, Some(&NSColor::windowBackgroundColor().colorWithAlphaComponent(0.85)));
    let r = Row::new(Rc::new(Grip(win, id)));
    r.setFrame(v.bounds());
    r.update(RowData { text: "Drag to move this page or take it out of the split. Click for options".into(), symbol: "ellipsis", mini: true, ..Default::default() });
    v.addSubview(&r);
    v
}
fn rotate(w: &Rc<Win>, id: Id) {
    if let Some(x) = w.s.borrow_mut().splits.iter_mut().find(|x| x.tabs.contains(&id)) { x.stacked = !x.stacked }
    w.refresh(false);
    w.animate_layout()
}

impl Sidebar {
    pub fn new(win: u64) -> Sidebar {
        let pan = Pan::new(rect(0.0, 0.0, 240.0, 800.0));
        let back_drop = panel(12.0);
        back_drop.setHidden(true);
        pan.addSubview(&back_drop);

        let nav = move |f: fn(&crate::web::Live)| move || with(win, |w| if let Some(l) = w.active_live() { f(&l) });
        let back = Btn::new("chevron.left", 13.0, "Back", nav(|l| unsafe { l.web.goBack(); }));
        let fwd = Btn::new("chevron.right", 13.0, "Forward", nav(|l| unsafe { l.web.goForward(); }));
        let reload = Btn::new("arrow.clockwise", 13.0, "Reload", nav(|l| unsafe {
            if l.web.isLoading() { l.web.stopLoading() } else { l.web.reload(); }
        }));
        let toggle = Btn::new("sidebar.left", 13.0, "Compact mode", move || with(win, |w| w.toggle_compact()));
        let pill = Btn::new("magnifyingglass", 11.0, "Address and search", move || with(win, |w| w.bar.open(w, true)));
        let site = Btn::new("slider.horizontal.3", 11.0, "Site options", move || with(win, |w| {
            let m = site_menu(w);
            m.popUpMenuPositioningItem_atLocation_inView(None, CGPoint::new(0.0, 30.0), Some(&w.side.site));
        }));
        let pass = Btn::new("key.fill", 11.0, "Fill in a password from Apple Passwords", move || with(win, |w| w.fill_password()));
        let exts = Pan::new(rect(0.0, 0.0, 0.0, 0.0));
        layer(&exts).setMasksToBounds(true);
        let ess = Pan::new(rect(0.0, 0.0, 0.0, 0.0));
        let clip = Pan::new(rect(0.0, 0.0, 0.0, 0.0));
        layer(&clip).setMasksToBounds(true);
        let bottom = Pan::new(rect(0.0, 0.0, 0.0, 0.0));
        let dl = Btn::new("arrow.down.circle", 14.0, "Downloads", move || with(win, |w| w.dls.toggle(w)));
        let add = Btn::new("plus", 13.0, "New…", move || with(win, |w| {
            let m = add_menu(w);
            m.popUpMenuPositioningItem_atLocation_inView(None, CGPoint::new(0.0, -8.0), Some(&w.side.add));
        }));
        bottom.addSubview(&dl);
        bottom.addSubview(&add);
        let grip = Pan::new(rect(0.0, 0.0, 6.0, 10.0));
        let _ = grip.ivars().on_drag.set(Box::new(move |dx, _| with(win, |w| {
            let dx = if app().settings.borrow().tabs == 1 { -dx } else { dx };
            let new = (w.side_width() + dx).clamp(180.0, 420.0);
            app().settings.borrow_mut().sidebar_width = new;
            w.layout(false);
            w.refresh(false);
        })));
        for v in [&back, &fwd, &reload, &toggle, &pill, &site, &pass] {
            pan.addSubview(v);
        }
        for v in [&exts, &clip, &ess, &bottom, &grip] {
            pan.addSubview(v);
        }
        let mark = Pan::new(rect(0.0, 0.0, 0.0, 0.0));
        layer(&mark).setCornerRadius(2.0);
        mark.setHidden(true);
        pan.addSubview(&mark);
        let _ = pan.ivars().on_layout.set(Box::new(move || with(win, |w| w.side.arrange(w, false))));
        let top = Pan::new(rect(0.0, 0.0, 0.0, 0.0));
        let top_drop = panel(12.0);
        top_drop.setHidden(true);
        top.addSubview(&top_drop);
        let _ = top.ivars().on_layout.set(Box::new(move || with(win, |w| w.side.arrange_top(w))));
        Sidebar {
            win, pan, top, back_drop, top_drop, back, fwd, reload, toggle, pill, site, pass, exts,
            ext_btns: RefCell::default(),
            ess, clip,
            pages: RefCell::default(),
            rows: RefCell::default(),
            bottom, dl,
            dots: RefCell::default(),
            add, grip, mark,
            at: Cell::new(None),
            swipe: Cell::new(0.0),
            swiping: Cell::new(false),
        }
    }

    /// Gives the parts that float over the page a background and a shadow.
    pub fn set_floating(&self, tabs: bool, bar: bool) {
        for (v, back, f) in [(&self.pan, &self.back_drop, tabs), (&self.top, &self.top_drop, bar)] {
            back.setHidden(!f);
            back.setFrame(v.bounds());
            let l = layer(v);
            l.setShadowOpacity(if f { 0.3 } else { 0.0 });
            l.setShadowRadius(14.0);
            l.setShadowOffset(CGSize::new(0.0, 3.0));
            shadow_path(v, v.bounds().size, layer(back).cornerRadius(), false);
        }
    }

    pub fn repaint(&self) {
        let dark = is_dark(&self.pan);
        fill(&self.pill, Some(&white(if dark { 1.0 } else { 0.0 }, 0.06)));
        for r in self.rows.borrow().values() {
            r.paint();
        }
        for p in self.pages.borrow().values() {
            fill(&p.line, Some(&white(if dark { 1.0 } else { 0.0 }, 0.12)));
        }
    }

    pub fn refresh_nav(&self, w: &Rc<Win>) {
        let l = w.active_live();
        let (b, f, on) = l.as_ref().map(|l| unsafe { (l.web.canGoBack(), l.web.canGoForward(), l.web.isLoading()) }).unwrap_or_default();
        self.back.set_enabled(b);
        self.fwd.set_enabled(f);
        self.reload.set_enabled(l.is_some());
        self.reload.set_symbol(if on { "xmark" } else { "arrow.clockwise" }, 13.0);
        self.reload.set_tip(if on { "Stop" } else { "Reload" });
        let u = w.active().and_then(|a| w.tab_url(a)).unwrap_or_default();
        self.pill.set_symbol(
            if u.is_empty() { "magnifyingglass" } else if u.starts_with("https:") { "lock.fill" } else if u.starts_with("http:") { "lock.open.fill" } else { "globe" },
            10.0,
        );
        self.pill.set_text(&if u.is_empty() { "Search or enter address".to_string() } else { address::pretty(&u) });
        self.site.set_enabled(!u.is_empty());
        self.pass.set_enabled(u.starts_with("http"));
        self.toggle.set_on(w.compact.get());
    }

    /// Where the downloads button is, in the coordinates of `v`.
    pub fn downloads_at(&self, v: &NSView) -> objc2_core_foundation::CGRect {
        self.dl.convertRect_toView(self.dl.bounds(), Some(v))
    }
    pub fn refresh_downloads(&self) {
        let d = app().downloads.borrow();
        let run: Vec<f64> = d.iter().filter(|d| d.state == "running").map(|d| d.progress()).collect();
        self.dl.set_symbol(if run.is_empty() { "arrow.down.circle" } else { "arrow.down.circle.fill" }, 14.0);
        self.dl.set_on(!run.is_empty());
        self.dl.set_tip(&if run.is_empty() { "Downloads".into() } else { format!("Downloads, {}%", (run.iter().sum::<f64>() / run.len() as f64 * 100.0) as i32) });
    }

    /// Makes views match the session, then positions them.
    pub fn refresh(&self, w: &Rc<Win>, anim: bool) {
        self.refresh_nav(w);
        self.refresh_exts(w);
        self.sync_pages(w);
        self.sync_dots(w);
        self.sync_rows(w);
        if anim {
            let id = self.win;
            animate(0.24, move || with(id, |w| w.side.arrange(w, true)), move || with(id, |w| w.side.hide_pages(w)));
        } else {
            self.arrange(w, false);
        }
    }

    pub fn refresh_exts(&self, w: &Rc<Win>) {
        let list = if app().settings.borrow().ext_icons { app().ext.list() } else { vec![] };
        let ids: Vec<String> = list.iter().map(|x| x.id.clone()).collect();
        let old: Vec<String> = self.ext_btns.borrow().iter().map(|x| x.0.clone()).collect();
        if ids != old {
            for (_, b) in self.ext_btns.borrow_mut().drain(..) {
                b.removeFromSuperview();
            }
            let win = self.win;
            for x in &list {
                let (id, id2) = (x.id.clone(), x.id.clone());
                let b = Btn::new("puzzlepiece.extension", 13.0, &x.name, move || with(win, |w| app().ext.click(w, &id)));
                b.set_menu(move || app().ext.menu(win, &id2));
                self.exts.addSubview(&b);
                self.ext_btns.borrow_mut().push((x.id.clone(), b));
            }
        }
        for (id, b) in self.ext_btns.borrow().iter() {
            app().ext.paint_button(w, id, b);
        }
    }
    /// Where an extension's popup belongs: its icon, or the button whose menu it is in.
    pub fn ext_button(&self, id: &str) -> Retained<Btn> {
        self.ext_btns.borrow().iter().find(|x| x.0 == id).map_or_else(|| self.site.clone(), |x| x.1.clone())
    }

    fn sync_pages(&self, w: &Rc<Win>) {
        let ids: Vec<Id> = w.s.borrow().workspaces.iter().map(|w| w.id).collect();
        let mut pages = self.pages.borrow_mut();
        pages.retain(|id, p| {
            let keep = ids.contains(id);
            if !keep {
                p.scroll.removeFromSuperview();
            }
            keep
        });
        for id in ids {
            pages.entry(id).or_insert_with(|| {
                let scroll = NSScrollView::new(mtm());
                scroll.setDrawsBackground(false);
                // macOS would push tabs on top down, below a title bar that isn't there.
                scroll.setAutomaticallyAdjustsContentInsets(false);
                scroll.setHasVerticalScroller(true);
                scroll.setAutohidesScrollers(true);
                scroll.setScrollerStyle(NSScrollerStyle::Overlay);
                scroll.setBorderType(NSBorderType::NoBorder);
                let doc = Pan::new(rect(0.0, 0.0, 100.0, 100.0));
                scroll.setDocumentView(Some(&doc));
                self.clip.addSubview(&scroll);
                let win = self.win;
                let _ = doc.ivars().on_menu.set(Box::new(move || app().win(win).map(|w| ws_menu(&w, id)).unwrap_or_else(|| menu(""))));
                let new = Btn::new("plus", 12.0, "New Tab", move || with(win, |w| w.bar.open(w, false)));
                new.set_text("New Tab");
                let clear = Btn::new("", 9.0, "Close all unpinned tabs", move || with(win, |w| clear_tabs(w, id)));
                clear.set_text("Clear");
                let line = Pan::new(rect(0.0, 0.0, 0.0, 1.0));
                fill(&line, Some(&white(if is_dark(&self.pan) { 1.0 } else { 0.0 }, 0.12)));
                for v in [&new, &clear] {
                    doc.addSubview(v);
                }
                doc.addSubview(&line);
                Page { scroll, doc, new, clear, line }
            });
        }
    }

    fn sync_dots(&self, w: &Rc<Win>) {
        let (ws, cur) = {
            let s = w.s.borrow();
            (s.workspaces.clone(), s.ws)
        };
        let same = {
            let d = self.dots.borrow();
            d.len() == ws.len() && d.iter().zip(&ws).all(|(a, b)| a.0 == b.id && a.1 == format!("{}{}", b.icon, b.name))
        };
        if !same {
            for (_, _, b) in self.dots.borrow_mut().drain(..) {
                b.removeFromSuperview();
            }
            let win = self.win;
            for x in &ws {
                let id = x.id;
                let b = Btn::new(&x.icon, 13.0, &format!("Workspace {}", x.name), move || with(win, |w| w.switch_ws(id)));
                b.set_menu(move || app().win(win).map(|w| ws_menu(&w, id)).unwrap_or_else(|| menu("")));
                self.bottom.addSubview(&b);
                self.dots.borrow_mut().push((id, format!("{}{}", x.icon, x.name), b));
            }
        }
        for (id, _, b) in self.dots.borrow().iter() {
            b.set_on(*id == cur);
        }
    }

    fn sync_rows(&self, w: &Rc<Win>) {
        let shown: HashSet<Id> = w.visible().into_iter().collect();
        let s = w.s.borrow().clone();
        let active = s.active();
        let left = app().settings.borrow().close_left;
        let (strip, thin) = (on_top(), narrow());
        let mut want: Vec<(Key, RowData, Retained<Pan>)> = vec![];
        {
            let pages = self.pages.borrow();
            for x in &s.workspaces {
                want.push((Key::Title(x.id), RowData { text: x.name.clone(), symbol: ws_symbol(&x.icon), header: true, mini: thin, ..Default::default() }, pages[&x.id].doc.clone()));
            }
            for f in &s.folders {
                want.push((Key::Folder(f.id), RowData { text: f.name.clone(), symbol: if f.open { "folder" } else { "folder.fill" }, note: if f.open { ", folder, open" } else { ", folder, closed" }, mini: thin, ..Default::default() }, pages[&f.ws].doc.clone()));
            }
            for t in &s.tabs {
                let l = w.live(t.id);
                let d = RowData {
                    text: t.label().into(),
                    icon: app().icon(&t.url),
                    symbol: match t.url.strip_prefix("brume://").map(|p| p.trim_end_matches('/')) {
                        Some("history") => "clock",
                        Some("bookmarks") => "bookmark",
                        Some("downloads") => "arrow.down.circle",
                        Some("extensions") => "puzzlepiece.extension",
                        Some("cookies") => "hand.raised",
                        Some(_) => "gearshape",
                        None if t.url.starts_with("webkit-extension:") => "puzzlepiece.extension",
                        None => "globe",
                    },
                    selected: active == Some(t.id),
                    visible: shown.contains(&t.id),
                    asleep: l.is_none(),
                    // Animating a row nobody sees would keep the screen drawing.
                    loading: (t.section == Section::Essential || t.ws == s.ws) && l.as_ref().is_some_and(|l| unsafe { l.web.isLoading() }),
                    audio: l.as_ref().is_some_and(|l| l.audio.get()),
                    tile: t.section == Section::Essential,
                    mini: thin || strip && t.section == Section::Pinned,
                    header: false,
                    closable: t.section == Section::Normal || l.is_some(),
                    left,
                    indent: if t.folder.is_some() && !strip { 14.0 } else { 0.0 },
                    color: s.cur_ws().color,
                    note: "",
                };
                want.push((Key::Tab(t.id), d, if t.section == Section::Essential { self.ess.clone() } else { pages[&t.ws].doc.clone() }));
            }
        }
        let keys: HashSet<Key> = want.iter().map(|x| x.0).collect();
        let gone: Vec<Retained<Row>> = {
            let mut rows = self.rows.borrow_mut();
            let dead: Vec<Key> = rows.keys().filter(|k| !keys.contains(k)).copied().collect();
            dead.iter().filter_map(|k| rows.remove(k)).collect()
        };
        for r in gone {
            let r2 = r.clone();
            animate(0.16, move || set_alpha(&r, 0.0, true), move || r2.removeFromSuperview());
        }
        for (k, d, parent) in want {
            let row = self.rows.borrow().get(&k).cloned();
            let row = row.unwrap_or_else(|| {
                let r = Row::new(Rc::new(Ev { win: self.win, key: k }));
                self.rows.borrow_mut().insert(k, r.clone());
                r
            });
            let parent: &NSView = &parent;
            if unsafe { row.superview() }.is_none_or(|p| !std::ptr::eq(&*p, parent)) {
                row.removeFromSuperview();
                parent.addSubview(&row);
                // Placed without animation the first time, and faded in.
                row.setFrame(rect(0.0, 0.0, 0.0, 0.0));
                row.setAlphaValue(0.0);
            }
            row.update(d);
        }
    }

    fn put(&self, k: Key, r: objc2_core_foundation::CGRect, anim: bool) {
        let Some(v) = self.rows.borrow().get(&k).cloned() else { return };
        let fresh = v.frame().size.width == 0.0;
        set_frame(&v, r, anim && !fresh);
        if v.alphaValue() < 1.0 {
            set_alpha(&v, 1.0, anim);
        }
    }

    pub fn arrange(&self, w: &Rc<Win>, anim: bool) {
        let b = self.pan.bounds().size;
        if b.width < 50.0 {
            return;
        }
        let s = w.s.borrow().clone();
        self.back_drop.setFrame(self.pan.bounds());
        let top = app().settings.borrow().bar();
        self.host(if top { &self.top } else { &self.pan });
        let thin = narrow();
        self.grip.setHidden(thin || on_top());
        if on_top() {
            self.arrange_top(w);
            return self.arrange_strip(w, &s, anim);
        }
        // The window buttons need the first row, unless the bar above the page has them.
        let mut y = if w.lights() == Lights::Bar { 8.0 } else { 42.0 };
        if top {
            self.arrange_top(w);
        } else {
            // Row 1, to the right of the window buttons.
            let mut x = b.width - PAD - 28.0;
            for v in [&self.reload, &self.fwd, &self.back] {
                v.setFrame(rect(x, 6.0, 28.0, 28.0));
                x -= 28.0;
            }
            self.toggle.setFrame(rect(x, 6.0, 28.0, 28.0));
            self.toggle.setHidden(x < 80.0);
            // Row 2, the address.
            self.pill.setFrame(rect(PAD, y, b.width - 2.0 * PAD - 66.0, 34.0));
            self.pass.setFrame(rect(b.width - PAD - 62.0, y, 30.0, 34.0));
            self.site.setFrame(rect(b.width - PAD - 30.0, y, 30.0, 34.0));
            y += 42.0;
            let n = self.ext_btns.borrow().len();
            let per = (((b.width - 2.0 * PAD) / 32.0) as usize).max(1);
            for (i, (_, e)) in self.ext_btns.borrow().iter().enumerate() {
                e.setFrame(rect((i % per) as f64 * 32.0, (i / per) as f64 * 32.0, 30.0, 30.0));
            }
            let eh = n.div_ceil(per) as f64 * 32.0;
            self.exts.setFrame(rect(PAD, y, b.width - 2.0 * PAD, eh));
            if n > 0 {
                y += eh + 6.0;
            }
        }
        // Essentials grid.
        let ess = s.list(s.ws, Section::Essential);
        let cols = ess.len().clamp(1, if thin { 1 } else if b.width < 230.0 { 3 } else { 4 });
        let tw = (b.width - 2.0 * PAD - 6.0 * (cols as f64 - 1.0)) / cols as f64;
        for (i, t) in ess.iter().enumerate() {
            self.put(Key::Tab(t.id), rect((i % cols) as f64 * (tw + 6.0), (i / cols) as f64 * 50.0, tw, 44.0), anim);
        }
        let gh = ess.len().div_ceil(cols) as f64 * 50.0;
        self.ess.setFrame(rect(PAD, y, b.width - 2.0 * PAD, gh));
        y += gh;

        let d = self.dots.borrow();
        // Icons only: downloads, workspaces and "New" go above each other.
        // ponytail: with very many workspaces their icons shrink to half the sidebar's height.
        let each = ((b.height / 2.0 - 72.0) / d.len().max(1) as f64).min(32.0);
        let bh = if thin { d.len() as f64 * each + 72.0 } else { 40.0 };
        self.clip.setFrame(rect(0.0, y, b.width, b.height - y - bh));
        self.arrange_pages(&s, anim);

        self.bottom.setFrame(rect(0.0, b.height - bh, b.width, bh));
        if thin {
            let x = (b.width - 30.0) / 2.0;
            for (i, (_, _, v)) in d.iter().enumerate() {
                v.setFrame(rect(x, 4.0 + i as f64 * each, 30.0, each - 2.0));
            }
            self.dl.setFrame(rect(x, bh - 68.0, 30.0, 30.0));
            self.add.setFrame(rect(x, bh - 36.0, 30.0, 30.0));
            return;
        }
        self.dl.setFrame(rect(PAD, 5.0, 30.0, 30.0));
        self.add.setFrame(rect(b.width - PAD - 30.0, 5.0, 30.0, 30.0));
        let room = b.width - 2.0 * PAD - 72.0;
        let dw = (room / d.len().max(1) as f64).min(32.0);
        let x0 = (b.width - dw * d.len() as f64) / 2.0;
        for (i, (_, _, v)) in d.iter().enumerate() {
            v.setFrame(rect(x0 + i as f64 * dw, 5.0, dw - 2.0, 30.0));
        }
        let right = app().settings.borrow().tabs == 1;
        self.grip.setFrame(rect(if right { 0.0 } else { b.width - 5.0 }, 0.0, 5.0, b.height));
        if let Some(w) = self.grip.window() {
            w.invalidateCursorRectsForView(&self.grip);
        }
    }

    /// Tabs on top, in one line: essentials, the workspace's tabs, then workspaces and downloads.
    fn arrange_strip(&self, w: &Rc<Win>, s: &Session, anim: bool) {
        let b = self.pan.bounds().size;
        // Still shaped like a sidebar: the window's layout comes next.
        if b.height > 100.0 {
            return;
        }
        let full = w.ns.styleMask().contains(NSWindowStyleMask::FullScreen);
        let mut x = if w.lights() == Lights::Tabs && !full { 80.0 } else { PAD };
        let y = (b.height - CHIP) / 2.0;
        let ess = s.list(s.ws, Section::Essential);
        for (i, t) in ess.iter().enumerate() {
            self.put(Key::Tab(t.id), rect(i as f64 * (PIN + 4.0), 0.0, PIN, CHIP), anim);
        }
        let ew = ess.len() as f64 * (PIN + 4.0);
        self.ess.setFrame(rect(x, y, ew, CHIP));
        x += ew;
        let d = self.dots.borrow();
        // One workspace has nothing to switch to.
        let shown = if d.len() > 1 { d.len() } else { 0 } as f64;
        let each = ((b.width / 4.0) / shown.max(1.0)).min(32.0);
        let bw = shown * each + 64.0 + PAD;
        self.bottom.setFrame(rect(b.width - bw, 0.0, bw, b.height));
        for (i, (_, _, v)) in d.iter().enumerate() {
            v.setFrame(if shown > 0.0 { rect(i as f64 * each, y, each - 2.0, CHIP) } else { rect(0.0, 0.0, 0.0, 0.0) });
        }
        self.dl.setFrame(rect(shown * each, y, 30.0, CHIP));
        self.add.setFrame(rect(shown * each + 32.0, y, 30.0, CHIP));
        self.clip.setFrame(rect(x, 0.0, (b.width - bw - x - 4.0).max(0.0), b.height));
        self.arrange_pages(s, anim);
        // A tab chosen from the keyboard may be out of sight.
        let a = s.active();
        if self.at.replace(a) != a && let Some(r) = a.and_then(|a| self.rows.borrow().get(&Key::Tab(a)).cloned()) {
            r.scrollRectToVisible(r.bounds());
        }
    }

    /// Moves the address and buttons to the sidebar or the bar above the page.
    fn host(&self, to: &Pan) {
        let v: &NSView = to;
        if unsafe { self.pill.superview() }.is_some_and(|p| std::ptr::eq(&*p, v)) {
            return;
        }
        for b in [&self.toggle, &self.back, &self.fwd, &self.reload, &self.pill, &self.pass, &self.site] {
            to.addSubview(b);
        }
        to.addSubview(&self.exts);
    }

    /// One line: buttons, address, then extensions.
    pub fn arrange_top(&self, w: &Rc<Win>) {
        let b = self.top.bounds().size;
        self.top_drop.setFrame(self.top.bounds());
        if !app().settings.borrow().bar() || b.width < 50.0 {
            return;
        }
        let full = w.ns.styleMask().contains(NSWindowStyleMask::FullScreen);
        let pad = if self.top_drop.isHidden() { 0.0 } else { 6.0 };
        let mut x = if w.lights() == Lights::Bar && !full { 76.0 } else { pad };
        let b = CGSize::new(b.width - pad, b.height);
        let y = (b.height - 28.0) / 2.0;
        self.toggle.setHidden(false);
        for v in [&self.toggle, &self.back, &self.fwd, &self.reload] {
            v.setFrame(rect(x, y, 28.0, 28.0));
            x += 28.0;
        }
        x += 6.0;
        // ponytail: extensions that don't fit are cut off; widen the window or remove some.
        let n = self.ext_btns.borrow().len() as f64;
        let room = (((b.width - x - 64.0 - 180.0) / 32.0).floor().max(0.0)).min(n) * 32.0;
        for (i, (_, e)) in self.ext_btns.borrow().iter().enumerate() {
            e.setFrame(rect(i as f64 * 32.0, 0.0, 30.0, 30.0));
        }
        self.exts.setFrame(rect(b.width - room, (b.height - 30.0) / 2.0, room, 30.0));
        self.site.setFrame(rect(b.width - room - 32.0, y, 28.0, 28.0));
        self.pass.setFrame(rect(b.width - room - 62.0, y, 28.0, 28.0));
        self.pill.setFrame(rect(x, y - 1.0, b.width - room - 68.0 - x, 30.0));
    }

    fn arrange_pages(&self, s: &Session, anim: bool) {
        let c = self.clip.bounds().size;
        let cur = s.workspaces.iter().position(|w| w.id == s.ws).unwrap_or(0) as f64;
        let pages = self.pages.borrow();
        for (i, x) in s.workspaces.iter().enumerate() {
            let Some(p) = pages.get(&x.id) else { continue };
            p.scroll.setHidden(!anim && self.swipe.get() == 0.0 && x.id != s.ws);
            set_frame(&p.scroll, rect((i as f64 - cur) * c.width + self.swipe.get(), 0.0, c.width, c.height), anim);
            let strip = on_top();
            p.scroll.setHasVerticalScroller(!strip);
            // The strip has no room for a bar; scrolling still works.
            p.scroll.setHorizontalScrollElasticity(if strip { NSScrollElasticity::Automatic } else { NSScrollElasticity::None });
            let size = if strip {
                CGSize::new(self.arrange_line(s, x.id, p, c, anim).max(c.width), c.height)
            } else {
                CGSize::new(c.width, self.arrange_page(s, x.id, p, c.width, anim).max(c.height))
            };
            if p.doc.frame().size != size {
                p.doc.setFrameSize(size);
            }
        }
    }

    /// Hides the workspaces beside the current one once they are still. They are out of sight,
    /// but VoiceOver would find them over the page.
    fn hide_pages(&self, w: &Rc<Win>) {
        if self.swipe.get() == 0.0 {
            let ws = w.s.borrow().ws;
            self.pages.borrow().iter().for_each(|(id, p)| p.scroll.setHidden(*id != ws));
        }
    }

    fn arrange_page(&self, s: &Session, ws: Id, p: &Page, w: f64, anim: bool) -> f64 {
        let full = w - 2.0 * PAD;
        let (height, thin) = (row(), narrow());
        let step = height + 2.0;
        let mut y = 4.0;
        if let Some(r) = self.rows.borrow().get(&Key::Title(ws)) {
            r.setHidden(false);
        }
        self.put(Key::Title(ws), rect(PAD, y, full, 28.0), anim);
        y += 32.0;
        let mut done: HashSet<Id> = HashSet::new();
        // Tabs shown together in a split share one line.
        let mut line = |t: &Tab, y: &mut f64| {
            if !done.insert(t.id) {
                return;
            }
            let mates: Vec<Id> = s.split_of(t.id).filter(|_| !thin).map(|x| x.tabs.iter().filter(|m| s.tab(**m).is_some_and(|m| m.section == t.section && m.ws == t.ws && m.folder == t.folder)).copied().collect()).unwrap_or(vec![t.id]);
            let n = mates.len() as f64;
            let cw = (full - 4.0 * (n - 1.0)) / n;
            for (i, m) in mates.iter().enumerate() {
                done.insert(*m);
                self.put(Key::Tab(*m), rect(PAD + i as f64 * (cw + 4.0), *y, cw, height), anim);
            }
            *y += step;
        };
        for f in s.folders.iter().filter(|f| f.ws == ws) {
            self.put(Key::Folder(f.id), rect(PAD, y, full, height), anim);
            y += step;
            for t in s.tabs.iter().filter(|t| t.folder == Some(f.id)) {
                let row = self.rows.borrow().get(&Key::Tab(t.id)).cloned();
                // A closed folder still shows the tab in use.
                let show = f.open || s.active() == Some(t.id);
                if let Some(r) = row {
                    r.setHidden(!show);
                }
                if show {
                    line(t, &mut y);
                }
            }
        }
        for t in s.list(ws, Section::Pinned).into_iter().filter(|t| t.folder.is_none()) {
            if let Some(r) = self.rows.borrow().get(&Key::Tab(t.id)) {
                r.setHidden(false);
            }
            line(t, &mut y);
        }
        y += 4.0;
        let normal = s.list(ws, Section::Normal);
        let clear = !normal.is_empty() && !thin;
        p.line.setHidden(false);
        set_frame(&p.line, rect(PAD + 6.0, y + 7.0, full - 12.0 - if clear { 50.0 } else { 0.0 }, 1.0), anim);
        p.clear.setHidden(!clear);
        set_frame(&p.clear, rect(w - PAD - 50.0, y - 4.0, 50.0, 22.0), anim);
        y += 20.0;
        // Kept in place when hidden: its position marks where pinned tabs end.
        let new = app().settings.borrow().new_tab_button;
        p.new.setHidden(!new);
        p.new.set_text(if thin { "" } else { "New Tab" });
        set_frame(&p.new, rect(PAD, y, full, if new { height } else { 0.0 }), anim);
        if new {
            y += step;
        }
        for t in normal {
            if let Some(r) = self.rows.borrow().get(&Key::Tab(t.id)) {
                r.setHidden(false);
            }
            line(t, &mut y);
        }
        y + 12.0
    }

    /// The tabs of a workspace side by side: folders, pinned tabs as icons, a line, then the others.
    fn arrange_line(&self, s: &Session, ws: Id, p: &Page, c: CGSize, anim: bool) -> f64 {
        let y = (c.height - CHIP) / 2.0;
        let show = |k: Key, on: bool| if let Some(r) = self.rows.borrow().get(&k) { r.setHidden(!on) };
        show(Key::Title(ws), false);
        p.clear.setHidden(true);
        let mut x = 2.0;
        for f in s.folders.iter().filter(|f| f.ws == ws) {
            self.put(Key::Folder(f.id), rect(x, y, 110.0, CHIP), anim);
            x += 114.0;
            for t in s.tabs.iter().filter(|t| t.folder == Some(f.id)) {
                let on = f.open || s.active() == Some(t.id);
                show(Key::Tab(t.id), on);
                if on {
                    self.put(Key::Tab(t.id), rect(x, y, PIN, CHIP), anim);
                    x += PIN + 4.0;
                }
            }
        }
        for t in s.list(ws, Section::Pinned).into_iter().filter(|t| t.folder.is_none()) {
            show(Key::Tab(t.id), true);
            self.put(Key::Tab(t.id), rect(x, y, PIN, CHIP), anim);
            x += PIN + 4.0;
        }
        // Its position marks where pinned tabs end, also when there are none.
        p.line.setHidden(x < 10.0);
        set_frame(&p.line, rect(x + 2.0, y + 6.0, 1.0, CHIP - 12.0), anim);
        x += if x < 10.0 { 0.0 } else { 9.0 };
        let normal = s.list(ws, Section::Normal);
        let new = app().settings.borrow().new_tab_button;
        let room = c.width - x - if new { CHIP + 6.0 } else { 2.0 };
        let tw = (room / normal.len().max(1) as f64 - 4.0).clamp(72.0, 220.0);
        for t in normal {
            show(Key::Tab(t.id), true);
            self.put(Key::Tab(t.id), rect(x, y, tw, CHIP), anim);
            x += tw + 4.0;
        }
        p.new.setHidden(!new);
        p.new.set_text("");
        set_frame(&p.new, rect(x, y, if new { CHIP } else { 0.0 }, CHIP), anim);
        x + if new { CHIP + 4.0 } else { 0.0 }
    }


    // --- drag and drop ---

    fn target(&self, w: &Rc<Win>, id: Id, p: CGPoint) -> Option<(Drop, objc2_core_foundation::CGRect)> {
        let s = w.s.borrow().clone();
        let q = self.pan.convertPoint_fromView(p, None);
        let size = self.pan.bounds().size;
        let side = app().settings.borrow().tabs;
        let (page, away) = match side {
            1 => (q.x < -10.0, q.x > size.width + 10.0),
            2 => (q.y > size.height + 10.0, q.y < -10.0),
            _ => (q.x > size.width + 10.0, q.x < -10.0),
        };
        if page {
            let cur = s.active()?;
            let base = match w.pane_at(p) {
                Some(b) if b != id => b,
                // Over its own page or between two: nothing to do.
                _ if s.split_of(cur).is_some_and(|x| x.tabs.contains(&id)) => return None,
                // The page in view goes beside the one used before it.
                _ => s.recent().into_iter().find(|t| *t != id)?,
            };
            let a = w.area.convertPoint_fromView(p, None);
            // Next to one page of a split, or in half of the whole area.
            let f = w.live(base).filter(|_| w.visible().contains(&base)).map_or(w.area.bounds(), |l| l.pane.frame());
            let (o, b) = (f.origin, f.size);
            let (x, y) = ((a.x - o.x) / b.width, (a.y - o.y) / b.height);
            // A split that stays keeps its direction.
            let stacked = s.split_of(base).filter(|x| x.tabs.iter().filter(|t| **t != id).count() > 1).map(|x| x.stacked);
            let stacked = stacked.unwrap_or(!(0.25..=0.75).contains(&y) && (0.2..0.8).contains(&x));
            let before = if stacked { y < 0.5 } else { x < 0.4 };
            let (hw, hh) = (b.width / 2.0, b.height / 2.0);
            let r = if stacked { rect(o.x, o.y + if before { 0.0 } else { hh }, b.width, hh) } else { rect(o.x + if before { 0.0 } else { hw }, o.y, hw, b.height) };
            return Some((Drop::Split { base, stacked, before }, self.pan.convertRect_fromView(r, Some(&w.area))));
        }
        if away {
            return None;
        }
        // Back on the line it shares with the rest of its split: nothing changes.
        let mates = s.split_of(id).map(|x| x.tabs.clone()).unwrap_or_default();
        if mates.iter().filter(|m| **m != id).filter_map(|m| self.rows.borrow().get(&Key::Tab(*m)).cloned()).any(|r| {
            let (q, b) = (r.convertPoint_fromView(p, None), r.bounds().size);
            !r.isHiddenOrHasHiddenAncestor() && q.x >= 0.0 && q.y >= 0.0 && q.x < b.width && q.y < b.height
        }) {
            return None;
        }
        if side == 2 {
            return self.target_line(&s, id, p);
        }
        let ef = self.ess.frame();
        // The strip above the tab list always accepts essentials, even when there are none yet.
        if q.y < ef.origin.y + ef.size.height + 6.0 {
            let ess: Vec<Id> = s.list(s.ws, Section::Essential).iter().map(|t| t.id).filter(|t| *t != id).collect();
            for t in &ess {
                let Some(r) = self.rows.borrow().get(&Key::Tab(*t)).map(|r| r.frame()) else { continue };
                let c = CGPoint::new(q.x - ef.origin.x, q.y - ef.origin.y);
                if c.y < r.origin.y + r.size.height && c.x < r.origin.x + r.size.width / 2.0 {
                    let m = rect(ef.origin.x + r.origin.x - 4.0, ef.origin.y + r.origin.y, 3.0, r.size.height);
                    return Some((Drop::Place { section: Section::Essential, folder: None, before: Some(*t) }, m));
                }
            }
            return Some((Drop::Place { section: Section::Essential, folder: None, before: None }, rect(PAD, ef.origin.y + ef.size.height - 2.0, size.width - 2.0 * PAD, 3.0)));
        }
        let pages = self.pages.borrow();
        let page = pages.get(&s.ws)?;
        let d = page.doc.convertPoint_fromView(p, None);
        let rows = self.rows.borrow();
        let at = |y: f64, indent: f64| {
            let o = self.pan.convertPoint_fromView(CGPoint::new(PAD + indent, y), Some(&page.doc));
            rect(o.x, o.y - 2.0, size.width - 2.0 * PAD - indent, 3.0)
        };
        let split_y = page.new.frame().origin.y;
        for f in s.folders.iter().filter(|f| f.ws == s.ws) {
            let r = rows.get(&Key::Folder(f.id))?.frame();
            if d.y >= r.origin.y && d.y < r.origin.y + r.size.height {
                return Some((Drop::Place { section: Section::Pinned, folder: Some(f.id), before: None }, at(r.origin.y + r.size.height, 14.0)));
            }
        }
        let mut last = None;
        for t in s.visual_order(s.ws).into_iter().filter(|t| *t != id) {
            let Some(t) = s.tab(t).filter(|t| t.section != Section::Essential) else { continue };
            let Some(r) = rows.get(&Key::Tab(t.id)).filter(|r| !r.isHidden()).map(|r| r.frame()) else { continue };
            // Stay on the pointer's side of the pinned/unpinned line.
            if (r.origin.y < split_y) != (d.y < split_y) {
                continue;
            }
            if d.y < r.origin.y + r.size.height / 2.0 {
                return Some((Drop::Place { section: t.section, folder: t.folder, before: Some(t.id) }, at(r.origin.y - 1.0, if t.folder.is_some() { 14.0 } else { 0.0 })));
            }
            last = Some(r.origin.y + r.size.height + 1.0);
        }
        let section = if d.y < split_y { Section::Pinned } else { Section::Normal };
        let y = last.unwrap_or(if section == Section::Pinned { page.line.frame().origin.y - 8.0 } else { split_y + row() + 2.0 });
        Some((Drop::Place { section, folder: None, before: None }, at(y, 0.0)))
    }

    /// Where a tab lands among tabs on top.
    fn target_line(&self, s: &Session, id: Id, p: CGPoint) -> Option<(Drop, objc2_core_foundation::CGRect)> {
        let pages = self.pages.borrow();
        let page = pages.get(&s.ws)?;
        let rows = self.rows.borrow();
        let q = self.pan.convertPoint_fromView(p, None);
        let ef = self.ess.frame();
        let mark = |x: f64, from: &NSView| rect(self.pan.convertPoint_fromView(CGPoint::new(x, 0.0), Some(from)).x - 2.0, ef.origin.y, 3.0, CHIP);
        let place = |section, folder, before| Drop::Place { section, folder, before };
        // Up to a little past the last essential, so there is a place to drop the first one.
        if q.x < ef.origin.x + ef.size.width + 10.0 {
            for t in s.list(s.ws, Section::Essential).iter().filter(|t| t.id != id) {
                let Some(r) = rows.get(&Key::Tab(t.id)).map(|r| r.frame()) else { continue };
                if q.x - ef.origin.x < r.origin.x + r.size.width / 2.0 {
                    return Some((place(Section::Essential, None, Some(t.id)), mark(r.origin.x, &self.ess)));
                }
            }
            return Some((place(Section::Essential, None, None), mark(ef.size.width, &self.ess)));
        }
        let d = page.doc.convertPoint_fromView(p, None);
        for f in s.folders.iter().filter(|f| f.ws == s.ws) {
            let r = rows.get(&Key::Folder(f.id))?.frame();
            if d.x >= r.origin.x && d.x < r.origin.x + r.size.width {
                return Some((place(Section::Pinned, Some(f.id), None), mark(r.origin.x + r.size.width + 2.0, &page.doc)));
            }
        }
        // Stay on the pointer's side of the pinned/unpinned line.
        let split = page.line.frame().origin.x + 4.0;
        let mut last = None;
        for t in s.visual_order(s.ws).into_iter().filter(|t| *t != id) {
            let Some(t) = s.tab(t).filter(|t| t.section != Section::Essential) else { continue };
            let Some(r) = rows.get(&Key::Tab(t.id)).filter(|r| !r.isHidden()).map(|r| r.frame()) else { continue };
            if (t.section == Section::Pinned) != (d.x < split) {
                continue;
            }
            if d.x < r.origin.x + r.size.width / 2.0 {
                return Some((place(t.section, t.folder, Some(t.id)), mark(r.origin.x - 2.0, &page.doc)));
            }
            last = Some(r.origin.x + r.size.width + 2.0);
        }
        let section = if d.x < split { Section::Pinned } else { Section::Normal };
        Some((place(section, None, None), mark(last.unwrap_or(split), &page.doc)))
    }

    fn show_drop(&self, w: &Rc<Win>, id: Id, p: CGPoint) {
        let t = self.target(w, id, p);
        let c = accent(w.s.borrow().cur_ws().color).0;
        instantly(|| {
            self.mark.setHidden(t.is_none());
            if let Some((d, r)) = t {
                self.mark.setFrame(r);
                let split = matches!(d, Drop::Split { .. });
                layer(&self.mark).setCornerRadius(if split { 10.0 } else { 1.5 });
                fill(&self.mark, Some(&rgba(c, if split { 0.35 } else { 1.0 })));
            }
        });
    }

    fn finish_drop(&self, w: &Rc<Win>, id: Id, p: CGPoint) {
        self.mark.setHidden(true);
        let t = self.target(w, id, p);
        match t {
            Some((Drop::Split { base, stacked, before }, _)) => {
                w.refresh(true);
                // Moving within a split: out first, or it would count as already there.
                if w.s.borrow().split_of(base).is_some_and(|x| x.tabs.contains(&id)) {
                    w.s.borrow_mut().unsplit(id);
                }
                w.split(base, id, Some(stacked));
                if before {
                    if let Some(x) = w.s.borrow_mut().splits.iter_mut().find(|x| x.tabs.contains(&base) && x.tabs.contains(&id)) {
                        let at = |t| x.tabs.iter().position(|m| *m == t).unwrap();
                        let (i, j) = (at(base), at(id));
                        x.tabs.swap(i, j);
                    }
                    w.refresh(true);
                    w.layout(false);
                }
            }
            Some((Drop::Place { section, folder, before }, _)) => {
                w.s.borrow_mut().place(id, section, folder, before);
                w.refresh(true);
                w.take_out(id);
            }
            None => w.refresh(true),
        }
    }

    // --- swiping between workspaces ---

    /// Handles a trackpad scroll over the sidebar. True when it was a sideways swipe.
    pub fn scrolled(&self, w: &Rc<Win>, e: &NSEvent) -> bool {
        let p = self.pan.convertPoint_fromView(e.locationInWindow(), None);
        let b = self.pan.bounds().size;
        // On top, a sideways scroll moves through the tabs.
        if on_top() {
            return false;
        }
        let inside = p.x >= 0.0 && p.y >= 0.0 && p.x < b.width && p.y < b.height;
        let phase = e.phase();
        let (dx, dy) = (e.scrollingDeltaX(), e.scrollingDeltaY());
        if !self.swiping.get() {
            if !inside || phase != NSEventPhase::Changed && phase != NSEventPhase::Began || dx.abs() <= dy.abs() * 1.5 || dx == 0.0 {
                return false;
            }
            self.swiping.set(true);
        }
        let s = w.s.borrow().clone();
        let i = s.workspaces.iter().position(|x| x.id == s.ws).unwrap_or(0);
        if phase == NSEventPhase::Ended || phase == NSEventPhase::Cancelled {
            let o = self.swipe.replace(0.0);
            self.swiping.set(false);
            let to = if o < -50.0 { s.workspaces.get(i + 1) } else if o > 50.0 && i > 0 { s.workspaces.get(i - 1) } else { None };
            match to {
                Some(x) => w.switch_ws(x.id),
                None => w.refresh(true),
            }
            return true;
        }
        if phase.is_empty() {
            // Momentum after the fingers left.
            return true;
        }
        let edge = (self.swipe.get() + dx > 0.0 && i == 0) || (self.swipe.get() + dx < 0.0 && i + 1 == s.workspaces.len());
        self.swipe.set(self.swipe.get() + if edge { dx * 0.25 } else { dx });
        // Only the pages move; their rows stay put inside them.
        let pages = self.pages.borrow();
        for (n, x) in s.workspaces.iter().enumerate() {
            let Some(p) = pages.get(&x.id) else { continue };
            p.scroll.setHidden(false);
            p.scroll.setFrameOrigin(CGPoint::new((n as f64 - i as f64) * self.clip.bounds().size.width + self.swipe.get(), 0.0));
        }
        true
    }
}

// --- workspace icons -------------------------------------------------------

pub const ICONS: [(&str, &str); 14] = [
    ("Home", "house.fill"), ("Work", "briefcase.fill"), ("School", "graduationcap.fill"), ("Code", "chevron.left.forwardslash.chevron.right"),
    ("Games", "gamecontroller.fill"), ("Music", "music.note"), ("Shopping", "cart.fill"), ("Travel", "airplane"), ("Money", "chart.line.uptrend.xyaxis"),
    ("Reading", "book.fill"), ("Chat", "bubble.left.fill"), ("Star", "star.fill"), ("Heart", "heart.fill"), ("Leaf", "leaf.fill"),
];
fn ws_symbol(i: &str) -> &'static str {
    ICONS.iter().find(|x| x.1 == i).map(|x| x.1).unwrap_or("circle.fill")
}

// --- menus -----------------------------------------------------------------

type Act = fn(&Rc<Win>, Id);
fn on(win: u64, id: Id, f: Act) -> impl Fn() + 'static {
    move || with(win, |w| f(w, id))
}

fn rename_tab(w: &Rc<Win>, id: Id) {
    let Some(t) = w.s.borrow().tab(id).map(|t| t.label().to_string()) else { return };
    let win = w.id;
    ask(&w.ns, "Rename tab", "Leave it empty to use the page's title.", &["Rename", "Cancel"], Some(&t), move |i, t| if i == 0 {
        with(win, |w| {
            if let Some(x) = w.s.borrow_mut().tab_mut(id) { x.custom_title = Some(t.trim().to_string()).filter(|t| !t.is_empty()) }
            w.refresh(false)
        })
    });
}
fn rename_folder(w: &Rc<Win>, id: Id) {
    let Some(t) = w.s.borrow().folders.iter().find(|f| f.id == id).map(|f| f.name.clone()) else { return };
    let win = w.id;
    ask(&w.ns, "Rename folder", "", &["Rename", "Cancel"], Some(&t), move |i, t| if i == 0 && !t.trim().is_empty() {
        with(win, |w| {
            if let Some(x) = w.s.borrow_mut().folders.iter_mut().find(|f| f.id == id) { x.name = t.trim().into() }
            w.refresh(false)
        })
    });
}
fn rename_ws(w: &Rc<Win>, id: Id) {
    let Some(t) = w.s.borrow().workspaces.iter().find(|f| f.id == id).map(|f| f.name.clone()) else { return };
    let win = w.id;
    ask(&w.ns, "Rename workspace", "", &["Rename", "Cancel"], Some(&t), move |i, t| if i == 0 && !t.trim().is_empty() {
        with(win, |w| {
            if let Some(x) = w.s.borrow_mut().ws_mut(id) { x.name = t.trim().into() }
            w.refresh(false)
        })
    });
}

pub fn new_folder(w: &Rc<Win>, tab: Option<Id>) {
    let id = {
        let mut s = w.s.borrow_mut();
        let (id, ws) = (s.new_id(), s.ws);
        s.folders.push(Folder { id, name: "New Folder".into(), ws, open: true });
        if let Some(t) = tab {
            s.place(t, Section::Pinned, Some(id), None);
        }
        id
    };
    w.refresh(true);
    rename_folder(w, id);
}

pub fn new_ws(w: &Rc<Win>) {
    let win = w.id;
    ask(&w.ns, "New workspace", "Each workspace has its own tabs and colour.", &["Create", "Cancel"], Some("Work"), move |i, t| if i == 0 {
        with(win, |w| {
            let t = if t.trim().is_empty() { "Workspace" } else { t.trim() };
            let id = {
                let mut s = w.s.borrow_mut();
                let n = s.workspaces.len();
                let icon = ICONS.iter().find(|x| x.0.eq_ignore_ascii_case(t)).unwrap_or(&ICONS[n % ICONS.len()]).1;
                s.add_workspace(t, icon, (n * 5) % COLORS.len())
            };
            w.refresh(false);
            w.switch_ws(id);
        })
    });
}

fn clear_tabs(w: &Rc<Win>, ws: Id) {
    let ids: Vec<Id> = w.s.borrow().list(ws, Section::Normal).iter().map(|t| t.id).collect();
    close_many(w, &ids);
}

fn close_many(w: &Rc<Win>, ids: &[Id]) {
    w.close_tabs(ids);
    w.toast(&if ids.len() == 1 { "Closed 1 tab. \u{21e7}\u{2318}T brings it back".into() } else { format!("Closed {} tabs. \u{21e7}\u{2318}T brings them back", ids.len()) });
}

fn tab_menu(w: &Rc<Win>, id: Id) -> Retained<NSMenu> {
    let m = menu("");
    let win = w.id;
    let s = w.s.borrow().clone();
    let Some(t) = s.tab(id) else { return m };
    let add = |t: &str, f: Act| m.addItem(&plain(t, on(win, id, f)));
    let line = || m.addItem(&NSMenuItem::separatorItem(mtm()));
    add("Reload", |w, id| if let Some(l) = w.live(id) { unsafe { l.web.reload() }; } else { w.select(id) });
    add("Duplicate", |w, id| if let Some(u) = w.tab_url(id) { w.open(&u, Some(id), true); });
    add("Copy Link", |w, id| if let Some(u) = w.tab_url(id) { copy(&u); w.toast("Link copied") });
    add("Rename…", rename_tab);
    line();
    let put = |sec: Section| move |w: &Rc<Win>, id: Id| {
        w.s.borrow_mut().place(id, sec, None, None);
        w.refresh(true)
    };
    let act = |t: &str, f: Box<dyn Fn(&Rc<Win>, Id)>| m.addItem(&plain(t, move || with(win, |w| f(w, id))));
    if t.section != Section::Essential { act("Add to Essentials", Box::new(put(Section::Essential))) }
    if t.section != Section::Pinned || t.folder.is_some() { act(if t.folder.is_some() { "Move out of Folder" } else { "Pin Tab" }, Box::new(put(Section::Pinned))) }
    if t.section != Section::Normal {
        act("Unpin Tab", Box::new(put(Section::Normal)));
        if t.home.as_ref().is_some_and(|h| *h != t.url) {
            add("Go to Home Page", |w, id| {
                let h = w.s.borrow().tab(id).and_then(|t| t.home.clone());
                if let Some(h) = h { w.navigate(id, &h) }
                w.select(id)
            });
        }
        add("Use Current Page as Home", |w, id| {
            if let Some(t) = w.s.borrow_mut().tab_mut(id) { t.home = Some(t.url.clone()) }
            app().touch();
            w.toast("This tab now opens on this page")
        });
    }
    let f = menu("");
    for x in s.folders.iter().filter(|f| f.ws == s.ws) {
        let fid = x.id;
        f.addItem(&plain(&x.name, move || with(win, |w| {
            w.s.borrow_mut().place(id, Section::Pinned, Some(fid), None);
            w.refresh(true)
        })));
    }
    f.addItem(&plain("New Folder…", move || with(win, |w| new_folder(w, Some(id)))));
    m.addItem(&submenu("Move to Folder", &f));
    if s.workspaces.len() > 1 {
        let f = menu("");
        for x in s.workspaces.iter().filter(|x| x.id != t.ws) {
            let to = x.id;
            f.addItem(&plain(&x.name, move || with(win, |w| {
                let (old, ws) = (w.active(), w.s.borrow().ws);
                w.s.borrow_mut().move_to_ws(id, to);
                w.after_switch(old, ws)
            })));
        }
        m.addItem(&submenu("Move to Workspace", &f));
    }
    line();
    if s.split_of(id).is_some() {
        add("Remove from Split", |w, id| {
            w.s.borrow_mut().unsplit(id);
            w.select(id)
        });
        add("Rotate Split", rotate);
    } else if s.active().is_some_and(|a| a != id) {
        add("Split with Current Tab", |w, id| if let Some(a) = w.active() { w.split(a, id, None) });
    }
    if w.live(id).is_some() {
        add("Put to Sleep", |w, id| w.try_sleep(id, true));
    }
    line();
    if t.section == Section::Normal {
        add("Close Tab", |w, id| w.close_tab(id, true));
        add("Close Other Tabs", |w, id| {
            let ids: Vec<Id> = { let s = w.s.borrow(); s.list(s.ws, Section::Normal).iter().map(|t| t.id).filter(|t| *t != id).collect() };
            close_many(w, &ids)
        });
    } else {
        add("Remove Tab", |w, id| w.close_tab(id, true));
    }
    line();
    layout_items(&m, w);
    m
}

fn on_folder(win: u64, f: impl Fn(&Rc<Win>) + 'static) -> impl Fn() + 'static {
    move || with(win, |w| f(w))
}

fn folder_menu(w: &Rc<Win>, id: Id) -> Retained<NSMenu> {
    let m = menu("");
    m.addItem(&plain("Rename…", on(w.id, id, rename_folder)));
    m.addItem(&plain("Open All Tabs", on(w.id, id, |w, id| {
        let ids: Vec<Id> = w.s.borrow().tabs.iter().filter(|t| t.folder == Some(id)).map(|t| t.id).collect();
        for t in ids { w.wake(t); }
        w.refresh(false)
    })));
    let s = w.s.borrow().clone();
    let shift = |t: &str, d: isize| m.addItem(&plain(t, on_folder(w.id, move |w| {
        w.s.borrow_mut().shift_folder(id, d);
        w.refresh(true)
    })));
    if s.folders.iter().filter(|f| f.ws == s.ws).count() > 1 {
        shift("Move Up", -1);
        shift("Move Down", 1);
    }
    if s.workspaces.len() > 1 {
        let f = menu("");
        for x in s.workspaces.iter().filter(|x| s.folders.iter().any(|f| f.id == id && f.ws != x.id)) {
            let to = x.id;
            f.addItem(&plain(&x.name, on_folder(w.id, move |w| {
                let (old, ws) = (w.active(), w.s.borrow().ws);
                w.s.borrow_mut().move_folder(id, to);
                w.after_switch(old, ws)
            })));
        }
        m.addItem(&submenu("Move to Workspace", &f));
    }
    m.addItem(&NSMenuItem::separatorItem(mtm()));
    m.addItem(&plain("Delete Folder and Close Its Tabs", on(w.id, id, |w, id| {
        let ids: Vec<Id> = w.s.borrow().tabs.iter().filter(|t| t.folder == Some(id)).map(|t| t.id).collect();
        w.s.borrow_mut().delete_folder(id);
        close_many(w, &ids)
    })));
    m.addItem(&plain("Delete Folder, Keep Tabs", on(w.id, id, |w, id| {
        w.s.borrow_mut().delete_folder(id);
        w.refresh(true)
    })));
    m
}

fn ws_menu(w: &Rc<Win>, id: Id) -> Retained<NSMenu> {
    let m = menu("");
    let win = w.id;
    let Some(x) = w.s.borrow().workspaces.iter().find(|x| x.id == id).cloned() else { return m };
    m.addItem(&plain("New Tab", move || with(win, |w| w.bar.open(w, false))));
    m.addItem(&plain("New Folder…", move || with(win, |w| new_folder(w, None))));
    m.addItem(&NSMenuItem::separatorItem(mtm()));
    m.addItem(&plain("Rename Workspace…", on(win, id, rename_ws)));
    let c = menu("");
    for (i, (n, a, _)) in COLORS.iter().enumerate() {
        let it = plain(n, move || with(win, |w| set_color(w, id, i)));
        let img = symbol("circle.fill", 12.0).and_then(|s| s.imageWithSymbolConfiguration(&NSImageSymbolConfiguration::configurationWithHierarchicalColor(&rgba(*a, 1.0))));
        it.setImage(img.as_deref());
        it.setState(if x.color == i { NSControlStateValueOn } else { NSControlStateValueOff });
        c.addItem(&it);
    }
    c.addItem(&NSMenuItem::separatorItem(mtm()));
    let own = plain("Your Own…", move || with(win, |w| pick_color(w, id, false)));
    own.setState(if x.color >= COLORS.len() { NSControlStateValueOn } else { NSControlStateValueOff });
    c.addItem(&own);
    c.addItem(&plain("Second Colour…", move || with(win, |w| pick_color(w, id, true))));
    m.addItem(&submenu("Colour", &c));
    let c = menu("");
    for (n, i) in ICONS {
        let it = plain(n, move || with(win, |w| {
            if let Some(x) = w.s.borrow_mut().ws_mut(id) { x.icon = i.into() }
            w.refresh(false)
        }));
        it.setImage(symbol(i, 12.0).as_deref());
        c.addItem(&it);
    }
    m.addItem(&submenu("Icon", &c));
    let sep = plain("Keep Logins Separate", move || with(win, |w| toggle_profile(w, id)));
    sep.setState(if x.profile.is_some() { NSControlStateValueOn } else { NSControlStateValueOff });
    if !w.private { m.addItem(&sep); }
    m.addItem(&NSMenuItem::separatorItem(mtm()));
    layout_items(&m, w);
    m.addItem(&NSMenuItem::separatorItem(mtm()));
    m.addItem(&plain("New Workspace…", move || with(win, new_ws)));
    if w.s.borrow().workspaces.len() > 1 {
        m.addItem(&plain("Delete Workspace…", on(win, id, delete_ws)));
    }
    m
}

pub fn set_color(w: &Rc<Win>, ws: Id, c: usize) {
    if let Some(x) = w.s.borrow_mut().ws_mut(ws) { x.color = c }
    w.refresh(false);
    w.repaint();
    w.layout(false)
}

/// Opens macOS's colour wheel, which also has a pipette, on the start or the end of a workspace's gradient.
pub fn pick_color(w: &Rc<Win>, ws: Id, end: bool) {
    // The panel does not keep its target alive.
    thread_local!(static PICK: RefCell<Option<Retained<Action>>> = const { RefCell::new(None) });
    let Some(old) = w.s.borrow().workspaces.iter().find(|x| x.id == ws).map(|x| x.color) else { return };
    let (a, z) = accent(old);
    // Until a second colour is chosen, it follows the first.
    let follow = old < COLORS.len() || old == free_one(a);
    let p = NSColorPanel::sharedColorPanel(mtm());
    // Setting the colour below must not reach the workspace picked for before.
    unsafe { p.setTarget(None) };
    p.setShowsAlpha(false);
    p.setContinuous(true);
    p.setMode(NSColorPanelMode::Wheel);
    p.setColor(&rgba(if end { z } else { a }, 1.0));
    let (win, q) = (w.id, p.clone());
    let act = Action::new(move || {
        let Some(c) = q.color().colorUsingColorSpace(&NSColorSpace::sRGBColorSpace()) else { return };
        let c = [c.redComponent(), c.greenComponent(), c.blueComponent()];
        with(win, |w| set_color(w, ws, if end { free(a, c) } else if follow { free_one(c) } else { free(c, z) }))
    });
    unsafe {
        p.setTarget(Some(&act));
        p.setAction(Some(objc2::sel!(fire:)));
    }
    PICK.set(Some(act));
    p.makeKeyAndOrderFront(None);
}

/// The layout switches people change often, so they need no trip to the settings.
fn layout_items(m: &NSMenu, w: &Rc<Win>) {
    let win = w.id;
    let add = |t: &str, on: bool, f: fn(&Rc<Win>)| {
        let i = plain(t, move || with(win, |w| f(w)));
        i.setState(if on { NSControlStateValueOn } else { NSControlStateValueOff });
        m.addItem(&i);
    };
    add("Compact Mode", w.compact.get(), |w| w.toggle_compact());
    if !on_top() {
        add("Icons Only", narrow(), |_| {
            { let mut s = app().settings.borrow_mut(); s.icons_only = !s.icons_only }
            app().settings_changed()
        });
    }
}

/// Gives a workspace its own cookies, or returns it to the shared ones. Its tabs reload.
fn toggle_profile(w: &Rc<Win>, id: Id) {
    let on = w.s.borrow().workspaces.iter().any(|x| x.id == id && x.profile.is_some());
    let (t, b, ok) = if on {
        ("Share logins with the other workspaces?", "The logins and site data of this workspace will be deleted. This can't be undone.", "Delete and Share")
    } else {
        ("Keep this workspace's logins separate?", "Its tabs will reload signed out, and you will need to sign in again here. Other workspaces keep their logins.", "Keep Separate")
    };
    let win = w.id;
    ask(&w.ns, t, b, &[ok, "Cancel"], None, move |i, _| if i == 0 { with(win, |w| switch_profile(w, id)) });
}
fn switch_profile(w: &Rc<Win>, id: Id) {
    let mut old = None;
    let ids: Vec<Id> = {
        let mut s = w.s.borrow_mut();
        let Some(x) = s.ws_mut(id) else { return };
        x.profile = match x.profile.take() {
            Some(p) => {
                old = Some(p);
                None
            }
            None => Some(NSUUID::new().UUIDString().to_string()),
        };
        s.tabs.iter().filter(|t| t.ws == id && t.section != Section::Essential).map(|t| t.id).collect()
    };
    for t in ids {
        w.sleep(t);
    }
    if let Some(p) = old {
        app().drop_logins(p);
    }
    w.refresh(false);
    w.layout(false);
    w.toast("Logins changed for this workspace");
}

fn delete_ws(w: &Rc<Win>, id: Id) {
    let n = w.s.borrow().tabs.iter().filter(|t| t.ws == id && t.section != Section::Essential).count();
    let win = w.id;
    ask(&w.ns, "Delete this workspace?", &if w.s.borrow().workspaces.iter().any(|x| x.id == id && x.profile.is_some()) { format!("Its {n} tabs will be closed and its separate logins deleted.") } else { format!("Its {n} tabs will be closed.") }, &["Delete", "Cancel"], None, move |i, _| if i == 0 {
        with(win, |w| {
            let (old, ws) = (w.active(), w.s.borrow().ws);
            let ids: Vec<Id> = w.s.borrow().tabs.iter().filter(|t| t.ws == id && t.section != Section::Essential).map(|t| t.id).collect();
            for t in &ids {
                app().ext.tab_closed(w, *t);
            }
            let (gone, logins) = {
                let mut s = w.s.borrow_mut();
                let p = s.ws_mut(id).and_then(|x| x.profile.clone());
                (s.delete_workspace(id), p)
            };
            for t in gone {
                w.drop_live(t);
            }
            if let Some(p) = logins {
                app().drop_logins(p);
            }
            w.after_switch(old, ws)
        })
    });
}

/// Periods offered for clearing the history, in seconds up to now. 0 is all of it.
pub const PERIODS: [(&str, i64); 5] = [("Last Hour…", 3600), ("Last 24 Hours…", 86400), ("Last 7 Days…", 604800), ("Last 4 Weeks…", 2419200), ("All of It…", 0)];

pub fn clear_history(w: &Rc<Win>, title: &str, secs: i64) {
    let from = if secs == 0 { 0 } else { crate::store::now() - secs };
    let n = app().store.count_history(from, i64::MAX);
    if n == 0 {
        return w.toast("Nothing in the history for that period");
    }
    let win = w.id;
    let what = if n == 1 { "1 page".to_string() } else { format!("{n} pages") };
    ask(&w.ns, &format!("Delete {what} from the history?"), &format!("{} This can't be undone.", title.replace('…', ".")), &["Delete", "Cancel"], None, move |i, _| if i == 0 {
        app().store.clear_history(from, i64::MAX);
        app().forget_unused_sites();
        with(win, |w| w.toast("History cleared"));
        // An open History page would still list them.
        for w in app().wins() {
            for (id, l) in w.lives() {
                if w.tab_url(id).is_some_and(|u| u.starts_with("brume://history")) { unsafe { l.web.reload() }; }
            }
        }
    });
}

fn add_menu(w: &Rc<Win>) -> Retained<NSMenu> {
    let m = menu("");
    let win = w.id;
    m.addItem(&plain("New Tab", move || with(win, |w| w.bar.open(w, false))));
    m.addItem(&plain("New Folder…", move || with(win, |w| new_folder(w, None))));
    m.addItem(&plain("New Workspace…", move || with(win, new_ws)));
    m.addItem(&NSMenuItem::separatorItem(mtm()));
    let c = menu("");
    for (t, secs) in PERIODS {
        c.addItem(&plain(t, move || with(win, |w| clear_history(w, t, secs))));
    }
    c.addItem(&plain("Other Period…", move || with(win, |w| w.show_page("history"))));
    m.addItem(&submenu("Clear History", &c));
    m.addItem(&plain("Clear Cookies…", move || with(win, |w| w.show_page("cookies"))));
    m.addItem(&NSMenuItem::separatorItem(mtm()));
    for (t, p) in [("Bookmarks", "bookmarks"), ("History", "history"), ("Extensions", "extensions"), ("Settings", "settings")] {
        m.addItem(&plain(t, move || with(win, |w| w.show_page(p))));
    }
    m
}

fn site_menu(w: &Rc<Win>) -> Retained<NSMenu> {
    let m = menu("");
    let win = w.id;
    let u = w.active().and_then(|a| w.tab_url(a)).unwrap_or_default();
    let web = u.starts_with("http");
    let add = |t: &str, on: bool, f: fn(&Rc<Win>)| {
        let i = plain(t, move || with(win, |w| f(w)));
        i.setEnabled(on);
        m.addItem(&i);
        i
    };
    if !app().settings.borrow().ext_icons && !app().ext.list().is_empty() {
        m.addItem(&submenu("Extensions", &app().ext.all(w)));
        m.addItem(&NSMenuItem::separatorItem(mtm()));
    }
    add("Copy Link", true, |w| if let Some(u) = w.active().and_then(|a| w.tab_url(a)) { copy(&u); w.toast("Link copied") });
    add(if app().store.is_bookmarked(&u) { "Remove Bookmark" } else { "Bookmark This Page" }, web, |w| w.toggle_bookmark());
    m.addItem(&NSMenuItem::separatorItem(mtm()));
    let i = add("Block Ads on This Site", web && app().settings.borrow().block_ads, |w| w.toggle_ads_here());
    i.setState(if web && app().blocks_ads(&u) { NSControlStateValueOn } else { NSControlStateValueOff });
    add("Clear Cookies and Data…", web, |w| w.clear_site_data());
    let site = address::site(address::host(&u));
    let kept = app().settings.borrow().keep_cookies.contains(&site);
    let i = plain("Always Keep This Site's Cookies", move || with(win, |w| {
        app().keep_cookies(&site, !kept);
        w.toast(&if kept { format!("A cleanup may now clear {site}") } else { format!("A cleanup never clears {site}") })
    }));
    i.setEnabled(web && !w.private);
    i.setState(if kept { NSControlStateValueOn } else { NSControlStateValueOff });
    m.addItem(&i);
    m.addItem(&NSMenuItem::separatorItem(mtm()));
    add("Zoom In", true, |w| w.zoom(Some(1.1)));
    add("Zoom Out", true, |w| w.zoom(Some(1.0 / 1.1)));
    add("Actual Size", true, |w| w.zoom(None));
    add("Find on Page…", true, |w| w.find.show(w));
    add("Print…", true, |w| w.print());
    m
}

impl Win {
    /// Opens one of the app's own pages, reusing its tab if there is one.
    pub fn show_page(self: &Rc<Self>, name: &str) {
        let u = format!("brume://{name}");
        let t = {
            let s = self.s.borrow();
            s.tabs.iter().find(|t| t.url.trim_end_matches('/') == u && t.ws == s.ws).map(|t| t.id)
        };
        match t {
            Some(t) => self.select(t),
            None => {
                self.open(&u, None, true);
            }
        }
    }
}
