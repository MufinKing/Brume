//! The floating address bar and the find bar.
use crate::app::app;
use crate::model::Id;
use crate::sidebar::with;
use crate::store::Entry;
use crate::util::*;
use crate::views::{Btn, Pan, Row, RowData, RowEvents};
use crate::web::Kind;
use crate::win::Win;
use crate::address;
use block2::RcBlock;
use objc2::DefinedClass;
use objc2::rc::Retained;
use objc2_app_kit::*;
use objc2_core_foundation::CGSize;
use objc2_web_kit::*;
use std::cell::{Cell, RefCell};
use std::rc::Rc;

const WIDTH: f64 = 640.0;
const MAX: usize = 8;

#[derive(Clone)]
enum Hit {
    Go(String, String),
    /// An open tab: window, tab, title, address.
    Tab(u64, Id, String, String),
    Search(String),
    Page(Entry),
}

pub struct UrlBar {
    win: u64,
    pub shade: Retained<Pan>,
    card: Retained<Pan>,
    blur: Retained<NSVisualEffectView>,
    field: Retained<NSTextField>,
    lens: Retained<NSImageView>,
    list: Retained<Pan>,
    rows: RefCell<Vec<Retained<Row>>>,
    hits: RefCell<Vec<Hit>>,
    sel: Cell<usize>,
    /// Whether Return loads in the current tab instead of a new one.
    current: Cell<bool>,
    /// Number of the latest search, so late answers to older ones are dropped.
    asked: Cell<u64>,
    _del: Retained<FieldDelegate>,
}

type OpenTab = (u64, Id, String, String);

/// Tabs one could switch to, last used first. Private and normal windows never see each other's.
fn open_tabs(w: &Rc<Win>) -> Vec<OpenTab> {
    let mut v = vec![];
    for x in app().wins().into_iter().filter(|x| x.id == w.id || !x.private && !w.private) {
        let s = x.s.borrow();
        let here = s.active().filter(|_| x.id == w.id);
        v.extend(s.tabs.iter().filter(|t| Some(t.id) != here).map(|t| (x.id != w.id, std::cmp::Reverse(t.used), (x.id, t.id, t.label().to_string(), t.url.clone()))));
    }
    v.sort_by_key(|t| (t.0, t.1));
    v.into_iter().map(|t| t.2).collect()
}

struct Pick(u64, usize);
impl RowEvents for Pick {
    fn click(&self) {
        with(self.0, |w| {
            w.bar.sel.set(self.1);
            w.bar.go(w)
        })
    }
    fn close(&self) {}
    fn audio(&self) {}
    fn menu(&self) -> Option<Retained<NSMenu>> {
        None
    }
}

impl UrlBar {
    pub fn new(win: u64) -> UrlBar {
        let shade = Pan::new(rect(0.0, 0.0, 0.0, 0.0));
        shade.setHidden(true);
        let _ = shade.ivars().on_click.set(Box::new(move || with(win, |w| w.bar.close(w))));
        let card = Pan::new(rect(0.0, 0.0, WIDTH, 60.0));
        card.ivars().fixed.set(true);
        // Swallow clicks so they do not reach the backdrop and close the bar.
        let _ = card.ivars().on_click.set(Box::new(|| {}));
        let l = layer(&card);
        l.setShadowOpacity(0.35);
        l.setShadowRadius(24.0);
        l.setShadowOffset(CGSize::new(0.0, 8.0));
        let blur = panel(16.0);
        card.addSubview(&blur);
        let lens = NSImageView::new(mtm());
        lens.setImage(symbol("magnifyingglass", 16.0).as_deref());
        lens.setContentTintColor(Some(&NSColor::secondaryLabelColor()));
        card.addSubview(&lens);
        let field = NSTextField::textFieldWithString(&ns(""), mtm());
        field.setBordered(false);
        field.setDrawsBackground(false);
        field.setFocusRingType(NSFocusRingType::None);
        field.setFont(Some(&NSFont::systemFontOfSize(18.0)));
        field.setPlaceholderString(Some(&ns("Search or enter address")));
        field.setUsesSingleLineMode(true);
        field.setAccessibilityLabel(Some(&ns("Address and search field")));
        card.addSubview(&field);
        let list = Pan::new(rect(0.0, 0.0, 0.0, 0.0));
        card.addSubview(&list);
        shade.addSubview(&card);
        let del = FieldDelegate::attach(
            &field,
            move |t| {
                let t = t.to_string();
                with(win, |w| w.bar.search(w, &t))
            },
            move |c| {
                let mut used = true;
                with(win, |w| match c {
                    "moveDown:" | "insertTab:" => w.bar.step(1),
                    "moveUp:" | "insertBacktab:" => w.bar.step(-1),
                    "insertNewline:" => w.bar.go(w),
                    "cancelOperation:" => w.bar.close(w),
                    _ => used = false,
                });
                used
            },
        );
        UrlBar { win, shade, card, blur, field, lens, list, rows: RefCell::default(), hits: RefCell::default(), sel: Cell::new(0), current: Cell::new(false), asked: Cell::new(0), _del: del }
    }

    pub fn is_open(&self) -> bool {
        !self.shade.isHidden()
    }

    pub fn open(&self, w: &Rc<Win>, current: bool) {
        w.close_glance(false);
        let u = w.active().filter(|_| current).and_then(|a| w.tab_url(a));
        self.current.set(u.is_some());
        let u = u.unwrap_or_default();
        self.field.setStringValue(&ns(&u));
        self.search(w, "");
        self.shade.setHidden(false);
        self.shade.setAlphaValue(0.0);
        self.layout();
        w.ns.makeFirstResponder(Some(&self.field));
        unsafe { self.field.selectText(None) };
        let to = self.card.frame();
        self.card.setFrame(rect(to.origin.x, to.origin.y - 14.0, to.size.width, to.size.height));
        let (s, c) = (self.shade.clone(), self.card.clone());
        animate(0.2, move || {
            set_alpha(&s, 1.0, true);
            set_frame(&c, to, true);
        }, || {});
    }

    pub fn close(&self, w: &Rc<Win>) {
        if !self.is_open() {
            return;
        }
        let (s, s2) = (self.shade.clone(), self.shade.clone());
        animate(0.12, move || set_alpha(&s, 0.0, true), move || if s2.alphaValue() < 0.05 { s2.setHidden(true) });
        match w.active_live() {
            Some(l) => w.ns.makeFirstResponder(Some(&l.web)),
            None => w.ns.makeFirstResponder(None),
        };
    }

    pub fn repaint(&self) {
        for r in self.rows.borrow().iter() {
            r.paint();
        }
    }

    pub fn layout(&self) {
        let b = self.shade.bounds().size;
        let n = self.hits.borrow().len();
        let w = WIDTH.min(b.width - 40.0);
        let h = 58.0 + if n > 0 { n as f64 * 40.0 + 8.0 } else { 0.0 };
        self.card.setFrame(rect((b.width - w) / 2.0, (b.height * 0.2).max(20.0), w, h));
        self.blur.setFrame(rect(0.0, 0.0, w, h));
        self.lens.setFrame(rect(18.0, 19.0, 20.0, 20.0));
        self.field.setFrame(rect(48.0, 17.0, w - 66.0, 25.0));
        self.list.setFrame(rect(8.0, 58.0, w - 16.0, n as f64 * 40.0));
        for (i, r) in self.rows.borrow().iter().enumerate() {
            r.setFrame(rect(0.0, i as f64 * 40.0, w - 16.0, 38.0));
        }
    }

    fn search(&self, w: &Rc<Win>, q: &str) {
        let q = q.trim();
        let engine = app().settings.borrow().engine;
        let mut hits = vec![];
        let open = open_tabs(w);
        let tab = |t: &OpenTab| Hit::Tab(t.0, t.1, t.2.clone(), t.3.clone());
        if !q.is_empty() {
            let u = address::resolve(q, engine);
            let site = u.starts_with(q) || address::host(&u) == q.split(['/', ':']).next().unwrap_or("");
            hits.push(Hit::Go(u.clone(), if site { u } else { format!("{q}  \u{2014}  Search with {}", address::ENGINES[engine.min(5)].0) }));
            let mut fits: Vec<_> = open.iter().filter_map(|t| Some((address::fit(q, &t.2, &t.3)?, t))).collect();
            // `open` is by last use, and this sort keeps that order between equals.
            fits.sort_by_key(|f| f.0);
            hits.extend(fits.iter().take(3).map(|f| tab(f.1)));
            // The very page typed is already open: offer that first.
            let u = address::resolve(q, engine);
            if let Some(t) = open.iter().find(|t| address::same_page(&t.3, &u)) {
                hits.retain(|h| !matches!(h, Hit::Tab(w, id, ..) if (*w, *id) == (t.0, t.1)));
                hits.insert(0, tab(t));
            }
        }
        // Nothing is offered before the first letter.
        // Private windows still suggest known pages; they only never record new ones.
        for e in if q.is_empty() { vec![] } else { app().store.suggest(q, MAX) } {
            match open.iter().find(|t| address::same_page(&t.3, &e.url)) {
                Some(t) if hits.iter().any(|h| matches!(h, Hit::Tab(w, id, ..) if (*w, *id) == (t.0, t.1))) => {}
                Some(t) => hits.push(tab(t)),
                None => hits.push(Hit::Page(e)),
            }
        }
        hits.truncate(MAX);
        self.ask_engine(w, q, engine);
        *self.hits.borrow_mut() = hits;
        self.sel.set(if q.is_empty() { usize::MAX } else { 0 });
        self.draw();
        self.layout();
    }

    /// Adds the search engine's own suggestions under the rest, if that is turned on.
    fn ask_engine(&self, w: &Rc<Win>, q: &str, engine: usize) {
        let n = self.asked.get() + 1;
        self.asked.set(n);
        // Addresses are nobody else's business, and one letter says little.
        let search = address::resolve(q, engine).starts_with(address::ENGINES[engine.min(5)].1) && q.chars().count() > 1;
        if w.private || !search || !app().settings.borrow().suggest {
            return;
        }
        let Some(u) = address::suggest_url(engine, q).and_then(|u| url(&u)) else { return };
        let (win, q) = (self.win, q.to_string());
        later(0.15, move || with(win, |w| {
            if w.bar.asked.get() != n || !w.bar.is_open() { return }
            let q = q.clone();
            fetch(&u, 100_000, move |b| with(win, |w| {
                let v: serde_json::Value = b.and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
                if w.bar.asked.get() != n || !w.bar.is_open() { return }
                {
                    let mut h = w.bar.hits.borrow_mut();
                    // History comes first, but leaves room for a few ideas.
                    h.truncate(MAX - 3);
                    let room = MAX - h.len();
                    h.extend(v[1].as_array().into_iter().flatten().filter_map(|s| s.as_str()).filter(|s| !s.eq_ignore_ascii_case(&q)).take(room).map(|s| Hit::Search(s.into())));
                }
                w.bar.draw();
                w.bar.layout();
            }));
        }));
    }

    fn draw(&self) {
        let hits = self.hits.borrow().clone();
        while self.rows.borrow().len() < hits.len() {
            let r = Row::new(Rc::new(Pick(self.win, self.rows.borrow().len())));
            self.list.addSubview(&r);
            self.rows.borrow_mut().push(r);
        }
        for (i, r) in self.rows.borrow().iter().enumerate() {
            r.setHidden(i >= hits.len());
            let Some(h) = hits.get(i) else { continue };
            let (text, u, symbol) = match h {
                Hit::Go(u, t) => (t.clone(), u.as_str(), if t == u { "globe" } else { "magnifyingglass" }),
                // The offer comes first, so a long title cannot push it out of sight.
                Hit::Tab(_, _, t, u) => (format!("Switch to tab  \u{2192}  {t}  \u{2014}  {}", address::pretty(u)), u.as_str(), "square.on.square"),
                Hit::Search(t) => (t.clone(), "", "magnifyingglass"),
                Hit::Page(e) => (if e.title.is_empty() { e.url.clone() } else { format!("{}  \u{2014}  {}", e.title, address::pretty(&e.url)) }, e.url.as_str(), if e.bookmarked { "bookmark" } else { "clock" }),
            };
            let icon = if symbol == "magnifyingglass" { None } else { app().icon(u) };
            r.update(RowData { text, icon, symbol, selected: i == self.sel.get(), ..Default::default() });
        }
    }

    fn step(&self, d: isize) {
        let n = self.hits.borrow().len();
        if n == 0 {
            return;
        }
        // Late suggestions must not move the rows under the chosen one.
        self.asked.set(self.asked.get() + 1);
        let s = self.sel.get();
        self.sel.set(if s == usize::MAX { if d > 0 { 0 } else { n - 1 } } else { (s as isize + d).rem_euclid(n as isize) as usize });
        self.draw();
        if let (Some(r), Some(w)) = (self.rows.borrow().get(self.sel.get()), self.card.window()) {
            announce(&w, &r.text());
        }
    }

    fn go(&self, w: &Rc<Win>) {
        let typed = self.field.stringValue().to_string();
        let hit = self.hits.borrow().get(self.sel.get()).cloned();
        let u = match hit {
            Some(Hit::Tab(win, id, ..)) => {
                self.close(w);
                return with(win, |w| {
                    w.select(id);
                    w.ns.makeKeyAndOrderFront(None);
                });
            }
            Some(Hit::Search(t)) => format!("{}{}", address::ENGINES[app().settings.borrow().engine.min(5)].1, address::encode(&t)),
            Some(Hit::Go(u, _)) => u,
            Some(Hit::Page(e)) => e.url,
            None if typed.trim().is_empty() => return self.close(w),
            None => address::resolve(&typed, app().settings.borrow().engine),
        };
        self.close(w);
        match w.active().filter(|_| self.current.get()) {
            Some(a) => w.navigate(a, &u),
            None => {
                w.open(&u, None, true);
            }
        }
    }
}

// --- switching with Ctrl-Tab ------------------------------------------------

/// Panel listing the latest tabs while Ctrl is held. The chosen one opens on release, so passing
/// over sleeping tabs does not wake them.
pub struct Switcher {
    win: u64,
    pub pan: Retained<Pan>,
    blur: Retained<NSVisualEffectView>,
    rows: RefCell<Vec<Retained<Row>>>,
    tabs: RefCell<Vec<Id>>,
    at: Cell<usize>,
}

struct Choose(u64, usize);
impl RowEvents for Choose {
    fn click(&self) {
        with(self.0, |w| {
            w.switch.at.set(self.1);
            w.switch.commit(w)
        })
    }
    fn close(&self) {}
    fn audio(&self) {}
    fn menu(&self) -> Option<Retained<NSMenu>> {
        None
    }
}

impl Switcher {
    pub fn new(win: u64) -> Switcher {
        let pan = Pan::new(rect(0.0, 0.0, 0.0, 0.0));
        pan.ivars().fixed.set(true);
        pan.setHidden(true);
        let l = layer(&pan);
        l.setShadowOpacity(0.35);
        l.setShadowRadius(24.0);
        let blur = panel(16.0);
        pan.addSubview(&blur);
        Switcher { win, pan, blur, rows: RefCell::default(), tabs: RefCell::default(), at: Cell::new(0) }
    }

    pub fn step(&self, w: &Rc<Win>, d: isize) {
        if self.pan.isHidden() {
            let mut v = w.s.borrow().recent();
            v.truncate(9);
            if v.len() < 2 {
                return;
            }
            // With no tab open, the first press lands on the latest one.
            self.at.set(if w.active().is_some() { 0 } else { v.len() - 1 });
            self.tabs.replace(v);
        }
        let ids = self.tabs.borrow().clone();
        self.at.set((self.at.get() as isize + d).rem_euclid(ids.len() as isize) as usize);
        while self.rows.borrow().len() < ids.len() {
            let r = Row::new(Rc::new(Choose(self.win, self.rows.borrow().len())));
            self.pan.addSubview(&r);
            self.rows.borrow_mut().push(r);
        }
        let b = w.root.bounds().size;
        let (wd, h) = (420f64.min(b.width - 40.0), ids.len() as f64 * 40.0 + 14.0);
        self.pan.setFrame(rect((b.width - wd) / 2.0, ((b.height - h) / 2.0).max(8.0), wd, h));
        self.blur.setFrame(rect(0.0, 0.0, wd, h));
        for (i, r) in self.rows.borrow().iter().enumerate() {
            let t = ids.get(i).and_then(|id| w.s.borrow().tab(*id).cloned());
            r.setHidden(t.is_none());
            let Some(t) = t else { continue };
            r.setFrame(rect(8.0, 8.0 + i as f64 * 40.0, wd - 16.0, 38.0));
            r.update(RowData { text: t.label().into(), icon: app().icon(&t.url), symbol: "globe", selected: i == self.at.get(), ..Default::default() });
        }
        self.pan.setHidden(false);
    }

    pub fn commit(&self, w: &Rc<Win>) {
        if self.cancel() {
            let id = self.tabs.borrow().get(self.at.get()).copied();
            if let Some(id) = id {
                w.select(id)
            }
        }
    }
    /// Hides the panel. True if it was showing.
    pub fn cancel(&self) -> bool {
        let was = !self.pan.isHidden();
        self.pan.setHidden(true);
        was
    }
}

// --- find ------------------------------------------------------------------

pub struct FindBar {
    pub pan: Retained<Pan>,
    field: Retained<NSTextField>,
    none: Retained<NSTextField>,
    _del: Retained<FieldDelegate>,
}

impl FindBar {
    pub fn new(win: u64) -> FindBar {
        let pan = Pan::new(rect(0.0, 0.0, 336.0, 40.0));
        pan.ivars().fixed.set(true);
        pan.setHidden(true);
        let blur = panel(12.0);
        blur.setFrame(pan.bounds());
        pan.addSubview(&blur);
        let l = layer(&pan);
        l.setShadowOpacity(0.25);
        l.setShadowRadius(10.0);
        let field = NSTextField::textFieldWithString(&ns(""), mtm());
        field.setBordered(false);
        field.setDrawsBackground(false);
        field.setFocusRingType(NSFocusRingType::None);
        field.setFont(Some(&NSFont::systemFontOfSize(14.0)));
        field.setPlaceholderString(Some(&ns("Find on page")));
        field.setFrame(rect(14.0, 10.0, 170.0, 20.0));
        field.setAccessibilityLabel(Some(&ns("Find on page")));
        pan.addSubview(&field);
        let none = label(11.0, false);
        none.setTextColor(Some(&NSColor::secondaryLabelColor()));
        none.setFrame(rect(184.0, 12.0, 60.0, 16.0));
        pan.addSubview(&none);
        let acts: [(&str, &str, fn(&Rc<Win>)); 3] = [
            ("chevron.up", "Previous match", |w| w.find.run(w, true)),
            ("chevron.down", "Next match", |w| w.find.run(w, false)),
            ("xmark", "Close find", |w| w.find.hide(w)),
        ];
        for (i, (s, t, f)) in acts.into_iter().enumerate() {
            let b = Btn::new(s, 11.0, t, move || with(win, |w| f(w)));
            b.setFrame(rect(246.0 + 28.0 * i as f64, 6.0, 28.0, 28.0));
            pan.addSubview(&b);
        }
        let del = FieldDelegate::attach(&field, move |_| with(win, |w| w.find.run(w, false)), move |c| {
            let mut used = true;
            with(win, |w| match c {
                "insertNewline:" => w.find.run(w, false),
                "cancelOperation:" => w.find.hide(w),
                _ => used = false,
            });
            used
        });
        FindBar { pan, field, none, _del: del }
    }

    pub fn show(&self, w: &Rc<Win>) {
        if w.active_live().is_none() {
            return;
        }
        self.pan.setHidden(false);
        w.ns.makeFirstResponder(Some(&self.field));
        unsafe { self.field.selectText(None) };
    }
    pub fn hide(&self, w: &Rc<Win>) {
        if self.pan.isHidden() {
            return;
        }
        self.pan.setHidden(true);
        self.none.setStringValue(&ns(""));
        if let Some(l) = w.active_live() {
            w.ns.makeFirstResponder(Some(&l.web));
            // Clears the highlighted match, except on our own pages.
            if l.kind == Kind::Web {
                l.eval("getSelection().removeAllRanges();''", |_| {});
            }
        }
    }
    pub fn run(&self, w: &Rc<Win>, back: bool) {
        let Some(l) = w.active_live() else { return };
        let q = self.field.stringValue();
        if q.is_empty() {
            return self.none.setStringValue(&ns(""));
        }
        let win = w.id;
        let b = RcBlock::new(move |r: std::ptr::NonNull<WKFindResult>| {
            let ok = unsafe { r.as_ref().matchFound() };
            with(win, |w| {
                w.find.none.setStringValue(&ns(if ok { "" } else { "No match" }));
                if !ok { announce(&w.ns, "No match") }
            })
        });
        unsafe {
            let c = WKFindConfiguration::new(mtm());
            c.setBackwards(back);
            c.setWraps(true);
            l.web.findString_withConfiguration_completionHandler(&q, Some(&c), &b);
        }
    }
}
