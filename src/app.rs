//! Everything shared by all windows.
use crate::ext::Extensions;
use crate::model::{Section, Session};
use crate::store::{self, Settings, Store};
use crate::util::*;
use crate::web::TabDelegate;
use crate::win::Win;
use crate::{address, adblock, zen};
use block2::RcBlock;
use objc2::{AnyThread, msg_send};
use objc2::rc::Retained;
use objc2_app_kit::*;
use objc2_core_foundation::CGRect;
use objc2_foundation::*;
use objc2_web_kit::*;
use serde::{Deserialize, Serialize};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Instant;

pub struct Download {
    /// Number in the list. `id` is an address, which a later download can reuse.
    pub n: usize,
    pub id: usize,
    pub path: PathBuf,
    pub state: &'static str,
    pub task: Option<Retained<WKDownload>>,
    pub _keep: Retained<TabDelegate>,
    pub url: String,
}
impl Download {
    pub fn progress(&self) -> f64 {
        match &self.task {
            Some(t) => t.progress().fractionCompleted(),
            None => 1.0,
        }
    }
}

pub struct App {
    pub settings: RefCell<Settings>,
    pub store: Store,
    pub windows: RefCell<Vec<Rc<Win>>>,
    pub rules: RefCell<Option<Retained<WKContentRuleList>>>,
    pub ext: Extensions,
    pub downloads: RefCell<Vec<Download>>,
    /// Sites a private window turned ad blocking off for. Never saved.
    pub private_exceptions: RefCell<Vec<String>>,
    pub icons: RefCell<HashMap<String, Option<Retained<NSImage>>>>,
    pub ua_suffix: String,
    dirty: Cell<bool>,
    quitting: Cell<bool>,
    last_win: Cell<u64>,
    /// Blockers and extensions still loading. Pages wait for them, so nothing slips through at startup.
    pub loading: Cell<usize>,
    pub pool: Retained<crate::web::Pool>,
    ticks: Cell<u32>,
}

#[derive(Serialize, Deserialize)]
pub struct Saved {
    session: Session,
    frame: [f64; 4],
}

thread_local!(static APP: Cell<Option<&'static App>> = const { Cell::new(None) });

/// The app. Only valid on the main thread after `start`.
pub fn app() -> &'static App {
    APP.get().expect("app started, on the main thread")
}
pub fn started() -> bool {
    APP.get().is_some()
}

pub fn start() {
    // First, so that a page process starts while the windows are being built.
    let pool = crate::web::new_pool();
    if pool.respondsToSelector(objc2::sel!(_warmInitialProcess)) {
        let _: () = unsafe { msg_send![&pool, _warmInitialProcess] };
    }
    let store = Store::open(&store::dir().join("brume.db")).unwrap_or_else(|e| {
        eprintln!("history database unavailable: {e}; using a temporary one");
        Store::open(std::path::Path::new(":memory:")).expect("in-memory database")
    });
    let v = NSProcessInfo::processInfo().operatingSystemVersion();
    let ua_suffix = format!("Version/{}.{} Safari/605.1.15", v.majorVersion, v.minorVersion);
    let a = App {
        settings: RefCell::new(store::load("settings.json").unwrap_or_default()),
        store,
        windows: RefCell::default(),
        rules: RefCell::default(),
        ext: Extensions::new(),
        downloads: RefCell::default(),
        private_exceptions: RefCell::default(),
        icons: RefCell::default(),
        ua_suffix,
        dirty: Cell::new(false),
        quitting: Cell::new(false),
        last_win: Cell::new(0),
        loading: Cell::new(1),
        pool,
        ticks: Cell::new(0),
    };
    // Lives as long as the process.
    APP.set(Some(Box::leak(Box::new(a))));
    let app = app();
    app.loading.set(1 + app.ext.recs().iter().filter(|r| r.enabled).count());
    MOTION.set(app.settings.borrow().motion);
    app.apply_look();
    app.load_rules(false);
    app.ext.load_all();
    let saved: Vec<Saved> = store::load("session.json").unwrap_or_default();
    if saved.is_empty() {
        app.new_window(false, None, None);
    }
    for s in saved {
        let f = s.frame;
        app.new_window(false, Some(s.session.sanitize()), Some(rect(f[0], f[1], f[2], f[3])));
    }
    // A broken extension must not keep pages from opening.
    later(2.0, || crate::app::app().loaded(usize::MAX));
    let b = RcBlock::new(|_: std::ptr::NonNull<NSTimer>| crate::app::app().tick());
    let t = unsafe { NSTimer::scheduledTimerWithTimeInterval_repeats_block(3.0, true, &b) };
    t.setTolerance(1.5);
}

fn pressure() -> i32 {
    unsafe extern "C" {
        fn sysctlbyname(n: *const std::ffi::c_char, o: *mut std::ffi::c_void, l: *mut usize, new: *const std::ffi::c_void, nl: usize) -> i32;
    }
    let (mut v, mut l) = (1i32, 4usize);
    let r = unsafe { sysctlbyname(c"kern.memorystatus_vm_pressure_level".as_ptr(), (&raw mut v).cast(), &mut l, std::ptr::null(), 0) };
    if r == 0 { v } else { 1 }
}

impl App {
    pub fn win(&self, id: u64) -> Option<Rc<Win>> {
        self.windows.borrow().iter().find(|w| w.id == id).cloned()
    }
    pub fn wins(&self) -> Vec<Rc<Win>> {
        self.windows.borrow().clone()
    }
    /// The window in use, or the most recent one.
    pub fn front(&self) -> Option<Rc<Win>> {
        let w = self.wins();
        w.iter().find(|w| w.ns.isKeyWindow()).or_else(|| w.iter().find(|w| w.ns.isMainWindow())).or(w.last()).cloned()
    }

    pub fn new_window(&self, private: bool, s: Option<Session>, frame: Option<CGRect>) -> Rc<Win> {
        self.last_win.set(self.last_win.get() + 1);
        let w = Win::new(self.last_win.get(), private, s.unwrap_or_default(), frame);
        self.windows.borrow_mut().push(w.clone());
        w.show();
        self.ext.window_opened(&w);
        w
    }

    pub fn window_closed(&self, id: u64) {
        let Some(w) = self.win(id) else { return };
        // Closing the last window keeps its tabs for next time.
        let last = self.wins().iter().filter(|w| !w.private).count() <= 1 && !w.private;
        if last {
            self.save_now();
        }
        self.ext.window_closed(&w);
        w.sleep_all();
        self.windows.borrow_mut().retain(|w| w.id != id);
        if !last && !self.quitting.get() {
            self.touch();
        }
        // AppKit is still using the window while it closes, so it is released a little later.
        later(1.0, move || {
            let _keep = &w;
        });
    }

    pub fn open_external(&self, u: &str) {
        let w = self.wins().into_iter().rev().find(|w| !w.private).unwrap_or_else(|| self.reopen_window());
        w.open(u, None, true);
        w.ns.makeKeyAndOrderFront(None);
    }

    /// Brings back the saved window after all of them were closed.
    pub fn reopen_window(&self) -> Rc<Win> {
        match store::load::<Vec<Saved>>("session.json").and_then(|mut v| v.pop()) {
            Some(s) => self.new_window(false, Some(s.session.sanitize()), Some(rect(s.frame[0], s.frame[1], s.frame[2], s.frame[3]))),
            None => self.new_window(false, None, None),
        }
    }

    pub fn touch(&self) {
        self.dirty.set(true);
    }
    pub fn save_now(&self) {
        let v: Vec<Saved> = self
            .wins()
            .iter()
            .filter(|w| !w.private)
            .map(|w| {
                let f = w.ns.frame();
                Saved { session: w.s.borrow().clone(), frame: [f.origin.x, f.origin.y, f.size.width, f.size.height] }
            })
            .collect();
        if !v.is_empty() {
            store::save("session.json", &v);
        }
        self.dirty.set(false);
    }
    pub fn quit(&self) {
        self.quitting.set(true);
        self.save_now();
        self.save_settings();
    }
    /// Light, dark, or whatever macOS uses. Pages follow the app.
    pub fn apply_look(&self) {
        let n = match self.settings.borrow().look {
            1 => Some(unsafe { NSAppearanceNameAqua }),
            2 => Some(unsafe { NSAppearanceNameDarkAqua }),
            _ => None,
        };
        NSApplication::sharedApplication(mtm()).setAppearance(n.and_then(NSAppearance::appearanceNamed).as_deref());
    }
    /// Shows changed settings in every window.
    pub fn settings_changed(&self) {
        self.save_settings();
        self.apply_look();
        let compact = self.settings.borrow().compact;
        for w in self.wins() {
            w.compact.set(compact);
            w.reveal.set(false);
            w.repaint();
            w.layout(false);
            w.refresh(false);
        }
    }

    /// Copies Zen's workspaces, tabs, bookmarks, history and shared settings.
    pub fn import_zen(&self) -> Result<serde_json::Value, String> {
        let places = store::zen_places().ok_or("No Zen profile was found.")?;
        let profile = places.parent().unwrap_or(&places);
        let w = self.wins().into_iter().rev().find(|w| !w.private).ok_or("Open a normal window first.")?;
        let (bookmarks, history) = self.store.import_places(&places)?;
        let added = match zen::session(profile) {
            Some(j) => zen::merge(&mut w.s.borrow_mut(), &j, &crate::sidebar::ICONS),
            None => vec![],
        };
        let mut hosts: Vec<String> = added.iter().map(|u| address::host(u).to_string()).filter(|h| !h.is_empty() && !Self::icon_file(h).exists()).collect();
        hosts.sort();
        hosts.dedup();
        for (h, b) in store::zen_icons(profile, &hosts) {
            if image(&b).is_some() {
                let _ = std::fs::write(Self::icon_file(&h), b);
                self.icons.borrow_mut().remove(&h);
            }
        }
        let settings = zen::settings(profile, &mut self.settings.borrow_mut());
        self.settings_changed();
        self.save_now();
        let extensions = self.ext.import(&w, zen::extensions(profile));
        Ok(serde_json::json!({"bookmarks": bookmarks, "history": history, "tabs": added.len(), "settings": settings, "extensions": extensions}))
    }

    pub fn save_settings(&self) {
        MOTION.set(self.settings.borrow().motion);
        store::save("settings.json", &*self.settings.borrow());
    }

    fn tick(&self) {
        if self.dirty.get() {
            self.save_now();
        }
        let level = pressure();
        let mins = self.settings.borrow().sleep_minutes;
        for w in self.wins() {
            w.check_sound();
            w.sleep_idle(mins, level);
            if self.downloads.borrow().iter().any(|d| d.state == "running") {
                w.refresh_downloads();
            }
        }
        self.ticks.set(self.ticks.get() + 1);
        if mins > 0 && self.ticks.get() % 10 == 0 {
            self.trim();
        }
    }

    /// Runs every half minute. Puts to sleep hidden tabs that keep the processor busy, then the
    /// longest unseen ones until awake tabs fit in a twelfth of the Mac's memory.
    fn trim(&self) {
        let budget = NSProcessInfo::processInfo().physicalMemory() / 12;
        let mut hidden = vec![];
        let mut size = HashMap::new();
        for w in self.wins() {
            let shown = w.visible();
            for (id, l) in w.lives() {
                let pid = l.pid();
                let (bytes, secs) = *size.entry(pid).or_insert_with(|| usage(pid));
                let was = l.spent.replace(Some((Instant::now(), secs)));
                let out = !shown.contains(&id);
                // A fifth of a core, for a page nobody is looking at.
                let busy = out && was.is_some_and(|(t, s)| secs - s > t.elapsed().as_secs_f64() * 0.2);
                l.hot.set(if busy { l.hot.get().saturating_add(1) } else { 0 });
                let pinned = w.s.borrow().tab(id).is_some_and(|t| t.section != Section::Normal);
                if pinned || !out || !l.may_try() {
                    continue;
                }
                if l.hot.get() >= 3 {
                    w.try_sleep(id, false);
                } else if l.seen.get().elapsed().as_secs() >= 120 {
                    hidden.push((l.seen.get(), bytes, w.clone(), id));
                }
            }
        }
        let mut total: u64 = size.values().map(|v| v.0).sum();
        hidden.sort_by_key(|h| h.0);
        for (_, bytes, w, id) in hidden {
            if total <= budget {
                break;
            }
            // A tab may refuse, or share its process: the next round counts again.
            total = total.saturating_sub(bytes);
            w.try_sleep(id, false);
        }
    }

    // --- ad blocking ---

    pub fn blocks_ads(&self, u: &str) -> bool {
        let s = self.settings.borrow();
        let h = address::host(u);
        s.block_ads && !s.ad_exceptions.iter().chain(self.private_exceptions.borrow().iter()).any(|e| e == h)
    }

    /// Loads the compiled rules, compiling the built-in list the first time.
    pub fn load_rules(&self, rebuild: bool) {
        let Some(st) = (unsafe { WKContentRuleListStore::defaultStore(mtm()) }) else { return };
        if rebuild {
            return self.compile(&adblock::convert(&[adblock::BUILTIN]), |_| {});
        }
        let b = RcBlock::new(move |l: *mut WKContentRuleList, _e: *mut NSError| match unsafe { Retained::retain(l) } {
            Some(l) => app().set_rules(l),
            None => app().compile(&adblock::convert(&[adblock::BUILTIN]), |_| {}),
        });
        unsafe { st.lookUpContentRuleListForIdentifier_completionHandler(Some(&ns("ads-1")), Some(&b)) };
    }

    /// Notes that `n` of the things pages wait for at startup are ready.
    pub fn loaded(&self, n: usize) {
        let left = self.loading.get().saturating_sub(n);
        if self.loading.replace(left) > 0 && left == 0 {
            for w in self.wins() {
                w.layout(false);
                w.refresh(false);
                if !w.bar.is_open() {
                    w.focus_page();
                }
            }
        }
    }

    fn set_rules(&self, l: Retained<WKContentRuleList>) {
        self.rules.replace(Some(l));
        self.loaded(1);
        for w in self.wins() {
            w.resync_rules();
        }
    }

    fn compile(&self, json: &str, done: impl Fn(bool) + 'static) {
        let Some(st) = (unsafe { WKContentRuleListStore::defaultStore(mtm()) }) else { return done(false) };
        let b = RcBlock::new(move |l: *mut WKContentRuleList, e: *mut NSError| {
            if let Some(e) = unsafe { e.as_ref() } {
                eprintln!("ad rules: {}", e.localizedDescription());
            }
            let l = unsafe { Retained::retain(l) };
            let ok = l.is_some();
            if let Some(l) = l {
                app().set_rules(l);
            }
            done(ok);
        });
        unsafe { st.compileContentRuleListForIdentifier_encodedContentRuleList_completionHandler(Some(&ns("ads-1")), Some(&ns(json)), Some(&b)) };
    }

    /// Downloads the full filter lists, converts them off the main thread and swaps them in.
    pub fn update_filters(&'static self, done: impl Fn(Result<(), &'static str>) + 'static) {
        type Done = Box<dyn Fn(Result<(), &'static str>)>;
        // Everyone who asked while one update runs gets its result.
        thread_local!(static WAIT: RefCell<Vec<Done>> = const { RefCell::new(vec![]) });
        let finish = |r: Result<(), &'static str>| WAIT.take().iter().for_each(|f| f(r));
        WAIT.with_borrow_mut(|w| w.push(Box::new(done)));
        if WAIT.with_borrow(|w| w.len()) > 1 {
            return;
        }
        let parts: Rc<RefCell<Vec<Option<String>>>> = Rc::default();
        for l in adblock::LISTS {
            let parts = parts.clone();
            fetch(&url(l).unwrap(), 20_000_000, move |b| {
                parts.borrow_mut().push(b.and_then(|b| String::from_utf8(b).ok()).filter(|t| t.starts_with("[Adblock")));
                if parts.borrow().len() < adblock::LISTS.len() {
                    return;
                }
                let got: Option<Vec<String>> = parts.borrow_mut().drain(..).collect();
                let Some(got) = got else { return finish(Err("The filter lists could not be downloaded.")) };
                std::thread::spawn(move || {
                    let mut l: Vec<&str> = got.iter().map(|s| s.as_str()).collect();
                    l.push(adblock::BUILTIN);
                    let json = adblock::convert(&l);
                    on_main(move || {
                        app().compile(&json, move |ok| {
                            if ok {
                                app().settings.borrow_mut().filters_updated = store::now() as u64;
                                app().save_settings();
                            }
                            finish(if ok { Ok(()) } else { Err("WebKit rejected the filter lists.") });
                        });
                    });
                });
            });
        }
    }

    // --- downloads ---

    pub fn download_started(&self, mut d: Download) {
        d.n = self.downloads.borrow().first().map_or(1, |x| x.n + 1);
        let name = d.path.file_name().unwrap_or_default().to_string_lossy().to_string();
        self.downloads.borrow_mut().insert(0, d);
        if let Some(w) = self.front() {
            w.toast(&format!("Downloading {name}"));
        }
        self.wins().iter().for_each(|w| w.refresh_downloads());
    }
    pub fn download_ended(&self, id: usize, state: &'static str) {
        let path = {
            let mut d = self.downloads.borrow_mut();
            let Some(d) = d.iter_mut().find(|d| d.id == id && d.state == "running") else { return };
            d.state = state;
            d.task = None;
            d.path.clone()
        };
        self.wins().iter().for_each(|w| w.refresh_downloads());
        let Some(w) = self.front() else { return };
        let name = path.file_name().unwrap_or_default().to_string_lossy().to_string();
        if state == "cancelled" {
            return;
        }
        if state != "done" {
            return w.toast(&format!("{name} failed to download"));
        }
        match path.extension().and_then(|e| e.to_str()) {
            // Only offered: a site can start a download by itself, but not open the "Add extension" window.
            Some("xpi" | "crx") => w.toast(&format!("Downloaded {name}. Add it from Downloads (\u{2318}J)")),
            _ => w.toast(&format!("Downloaded {name}")),
        }
    }

    /// Opens, shows, cancels or takes off the list the download with this number.
    pub fn download_act(&self, n: usize, what: &str) {
        let Some((path, task, id, from)) = self.downloads.borrow().iter().find(|d| d.n == n).map(|d| (d.path.clone(), d.task.clone(), d.id, address::host(&d.url).to_string())) else { return };
        let package = matches!(path.extension().and_then(|e| e.to_str()), Some("xpi" | "crx"));
        let file = NSURL::fileURLWithPath(&ns(&path.to_string_lossy()));
        let front = self.front();
        let gone = !path.exists();
        match what {
            "open" | "reveal" if gone => if let Some(w) = front { w.toast("This file was moved or deleted") },
            "install" | "open" if package || what == "install" => if let Some(w) = front { self.ext.offer_install(&w, path, &from) },
            // macOS marks downloads and checks them itself when they are opened.
            "open" => if !NSWorkspace::sharedWorkspace().openURL(&file) && let Some(w) = front { w.toast("No app can open this file") },
            "reveal" => NSWorkspace::sharedWorkspace().activateFileViewerSelectingURLs(&NSArray::from_retained_slice(&[file])),
            "cancel" => if let Some(t) = task {
                unsafe { t.cancel(None) };
                self.download_ended(id, "cancelled");
            },
            "remove" => {
                self.downloads.borrow_mut().retain(|d| d.n != n || d.state == "running");
                self.wins().iter().for_each(|w| w.refresh_downloads());
            }
            _ => {}
        }
    }

    // --- traces on disk ---

    /// Deletes the separate logins of a workspace that no longer uses them.
    pub fn drop_logins(&self, uuid: String) {
        // WebKit refuses while a page still uses them, and pages take a moment to go.
        later(3.0, move || {
            let Some(u) = NSUUID::initWithUUIDString(NSUUID::alloc(), &ns(&uuid)) else { return };
            let b = RcBlock::new(|e: *mut NSError| if let Some(e) = unsafe { e.as_ref() } { eprintln!("separate logins: {}", e.localizedDescription()) });
            unsafe { WKWebsiteDataStore::removeDataStoreForIdentifier_completionHandler(&u, &b, mtm()) };
        });
    }
    pub fn keep_cookies(&self, host: &str, on: bool) {
        let h = address::site(host);
        self.settings.borrow_mut().keep_cookies.retain(|x| *x != h);
        if on && !h.is_empty() {
            self.settings.borrow_mut().keep_cookies.push(h);
        }
        self.save_settings();
    }
    /// Removes icons and zoom levels of sites that are no longer in the history, bookmarks or tabs.
    pub fn forget_unused_sites(&self) {
        let mut keep: Vec<String> = self.store.history("", usize::MAX).into_iter().chain(self.store.bookmarks("")).map(|e| e.url).collect();
        for w in self.wins().iter().filter(|w| !w.private) {
            keep.extend(w.s.borrow().tabs.iter().map(|t| t.url.clone()));
        }
        let hosts: std::collections::HashSet<&str> = keep.iter().map(|u| address::host(u)).collect();
        let files: std::collections::HashSet<PathBuf> = hosts.iter().map(|h| Self::icon_file(h)).collect();
        for f in std::fs::read_dir(store::dir().join("icons")).into_iter().flatten().flatten().map(|f| f.path()).filter(|f| !files.contains(f)) {
            let _ = std::fs::remove_file(f);
        }
        self.icons.borrow_mut().retain(|h, _| hosts.contains(h.as_str()));
        self.settings.borrow_mut().zooms.retain(|h, _| hosts.contains(h.as_str()));
        self.save_settings();
    }

    // --- icons ---

    fn icon_file(host: &str) -> PathBuf {
        let d = store::dir().join("icons");
        let _ = std::fs::create_dir_all(&d);
        d.join(host.replace(|c: char| !c.is_ascii_alphanumeric() && c != '.' && c != '-', "_"))
    }
    pub fn icon(&self, u: &str) -> Option<Retained<NSImage>> {
        let h = address::host(u);
        if h.is_empty() {
            return None;
        }
        if let Some(i) = self.icons.borrow().get(h) {
            return i.clone();
        }
        let i = std::fs::read(Self::icon_file(h)).ok().and_then(|b| image(&b));
        self.icons.borrow_mut().insert(h.into(), i.clone());
        i
    }
    /// Fetches a site's icon unless it is already known. Private windows leave nothing on disk.
    pub fn fetch_icon(&self, page: &str, icon: &str, private: bool) {
        let h = address::host(page).to_string();
        if h.is_empty() || !icon.starts_with("http") || self.icon(page).is_some() {
            return;
        }
        let Some(u) = url(icon) else { return };
        fetch(&u, 1_000_000, move |b| {
            let Some((b, i)) = b.and_then(|b| image(&b).map(|i| (b, i))) else { return };
            if !private {
                let _ = std::fs::write(Self::icon_file(&h), b);
            }
            app().icons.borrow_mut().insert(h.clone(), Some(i));
            app().wins().iter().for_each(|w| w.refresh(false));
        });
    }
}
