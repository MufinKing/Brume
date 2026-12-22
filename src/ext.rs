//! Browser extensions, run by WebKit's own extension engine.
use crate::app::app;
use crate::model::{Id, Section};
use crate::store;
use crate::util::*;
use crate::views::Btn;
use crate::win::Win;
use crate::zen::Addon;
use block2::{DynBlock, RcBlock};
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, NSObject, NSObjectProtocol, ProtocolObject};
use objc2::{DefinedClass, MainThreadOnly, Message, define_class, msg_send};
use objc2_app_kit::*;
use objc2_core_foundation::{CGRect, CGSize};
use objc2_foundation::*;
use objc2_web_kit::*;
use serde::{Deserialize, Serialize};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::ptr::NonNull;
use std::rc::Rc;

#[derive(Serialize, Deserialize, Clone, Default)]
#[serde(default)]
pub struct Rec {
    pub id: String,
    pub name: String,
    pub version: String,
    pub file: String,
    pub enabled: bool,
    pub private: bool,
    /// Optional permissions the user granted after installing.
    pub perms: Vec<String>,
    pub hosts: Vec<String>,
}

pub struct Item {
    pub id: String,
    pub name: String,
}

type TabP = ProtocolObject<dyn WKWebExtensionTab>;
type WinP = ProtocolObject<dyn WKWebExtensionWindow>;

pub struct Extensions {
    pub controller: Retained<WKWebExtensionController>,
    _del: Retained<ExtDelegate>,
    recs: RefCell<Vec<Rec>>,
    ctx: RefCell<HashMap<String, Retained<WKWebExtensionContext>>>,
    tabs: RefCell<HashMap<(u64, Id), Retained<ExtTab>>>,
    wins: RefCell<HashMap<u64, Retained<ExtWin>>>,
    pub errors: RefCell<HashMap<String, String>>,
}

const COMPAT: &str = include_str!("../assets/ext-compat.js");
const COMPAT_FILE: &str = "brume-compat.js";

/// Blockers whose Firefox version blocks nothing in WebKit, with the Chrome Web Store's one that does.
const FOR_WEBKIT: [(&str, &str); 3] = [
    ("jid1-MnnxcxisBPnSXQ@jetpack", "pkehgijcmpdhfbdbbnkijodmdjhbjlgp"), // Privacy Badger
    ("jid1-BoFifL9Vbdl2zQ@jetpack", "ldpochfccmkkmhdbclfhpagapcfdljkj"), // Decentraleyes
    ("uBlock0@raymondhill.net", "ddkjiahejlhfcafbddmgiahcphecmpfh"),     // uBlock Origin, as uBlock Origin Lite
];
/// Cannot run here, and Brume offers the same passwords itself.
const APPLE: &str = "password-manager-firefox-extension@apple.com";

fn asks(m: &NSDictionary<NSString, AnyObject>, any: &[&str]) -> bool {
    let perms = m.objectForKey(&ns("permissions")).and_then(|p| p.downcast::<NSArray>().ok());
    perms.is_some_and(|p| any.iter().any(|n| p.containsObject(&ns(n))))
}
const RULES: [&str; 2] = ["declarativeNetRequest", "declarativeNetRequestWithHostAccess"];
/// Whether this is a blocker WebKit can run with a little help, like Privacy Badger. See `adapt`.
fn needs_help(m: &NSDictionary<NSString, AnyObject>) -> bool {
    asks(m, &RULES) && asks(m, &["privacy", "webRequest"])
}
/// Adds `COMPAT` to an extension's own pages, such as its popup and settings.
fn pages(d: &Path) {
    for p in std::fs::read_dir(d).into_iter().flatten().flatten().map(|e| e.path()) {
        if p.is_dir() {
            pages(&p)
        } else if p.extension().is_some_and(|x| x == "html")
            && let Ok(s) = std::fs::read_to_string(&p)
            && let Some(i) = s.to_ascii_lowercase().find("<head>")
        {
            let (a, b) = s.split_at(i + 6);
            let _ = std::fs::write(&p, format!("{a}<script src=\"/{COMPAT_FILE}\"></script>{b}"));
        }
    }
}
/// Has an unpacked extension run `COMPAT` before its background code.
fn adapt(folder: &Path) -> Option<()> {
    let m: serde_json::Value = serde_json::from_str(std::fs::read_to_string(folder.join("manifest.json")).ok()?.trim_start_matches('\u{feff}')).ok()?;
    let b = &m["background"];
    let main = b["service_worker"].as_str().or_else(|| b["scripts"][0].as_str())?.trim_start_matches('/');
    // The path comes from the package and must not lead out of it.
    if !Path::new(main).components().all(|c| matches!(c, std::path::Component::Normal(_) | std::path::Component::CurDir)) {
        return None;
    }
    let main = folder.join(main);
    let js = std::fs::read_to_string(&main).ok()?;
    // Imports run first, so a module has to import it too.
    let first = if b["type"] == "module" { format!("import \"/{COMPAT_FILE}\";\n") } else { format!("{COMPAT}\n") };
    std::fs::write(main, first + &js).ok()?;
    pages(folder);
    std::fs::write(folder.join(COMPAT_FILE), COMPAT).ok()
}

/// Chrome packages are a ZIP archive behind a signature header.
pub fn unwrap_crx(b: &[u8]) -> Option<&[u8]> {
    let n = |i: usize| Some(u32::from_le_bytes(b.get(i..i + 4)?.try_into().ok()?) as usize);
    let z = if b.starts_with(b"Cr24") {
        match n(4)? {
            2 => b.get(16usize.checked_add(n(8)?)?.checked_add(n(12)?)?..)?,
            3 => b.get(12usize.checked_add(n(8)?)?..)?,
            _ => return None,
        }
    } else {
        b
    };
    z.starts_with(b"PK\x03\x04").then_some(z)
}

/// The same sites, one scheme at a time, as the rule engine wants them.
fn patterns(m: &str) -> Vec<String> {
    let all = if m == "<all_urls>" { "*://*/*" } else { m };
    match all.strip_prefix("*://") {
        Some(rest) => vec![format!("http://{rest}"), format!("https://{rest}")],
        None => vec![all.to_string()],
    }
}

/// What WebKit has no interface for, by the permission that asks for it, and whether an extension is likely pointless without it.
/// Found by asking for every permission in macOS 27 and seeing which `chrome.*` objects were there.
const MISSING: [(&str, &str, bool); 21] = [
    ("debugger", "controlling pages through developer tools", true),
    ("proxy", "changing how you connect, as VPNs do", true),
    ("tabCapture", "recording a tab's sound or picture", true),
    ("desktopCapture", "recording the screen", true),
    ("userScripts", "running your own scripts", true),
    ("contextualIdentities", "container tabs", true),
    ("sidePanel", "a side panel", true),
    ("bookmarks", "your bookmarks", false),
    ("browsingData", "clearing browsing data", false),
    ("contentSettings", "settings per site", false),
    ("downloads", "downloads", false),
    ("fontSettings", "font settings", false),
    ("history", "your history", false),
    ("identity", "signing in through the browser", false),
    ("management", "managing other extensions", false),
    ("pageCapture", "saving pages", false),
    ("readingList", "the reading list", false),
    ("sessions", "recently closed tabs", false),
    ("tabGroups", "tab groups", false),
    ("topSites", "your most visited sites", false),
    ("tts", "reading aloud", false),
];

fn dict(m: &NSDictionary<NSString, AnyObject>, k: &str) -> Option<Retained<NSDictionary>> {
    m.objectForKey(&ns(k)).and_then(|v| v.downcast::<NSDictionary>().ok())
}

/// What the extension asks for that WebKit lacks: what it likely cannot do without, then the rest.
fn missing(m: &NSDictionary<NSString, AnyObject>) -> (Vec<&'static str>, Vec<&'static str>) {
    // With a popup too, the panel is only one way in. Blockers use scripts of the user's for extras.
    let popup = ["action", "browser_action"].iter().any(|k| dict(m, k).is_some_and(|d| d.objectForKey(&ns("default_popup")).is_some()));
    let asked = |p: &str| asks(m, &[p]) || p == "sidePanel" && dict(m, "sidebar_action").is_some();
    let (core, rest): (Vec<_>, Vec<_>) = MISSING.iter().filter(|(p, ..)| asked(p) && !(*p == "userScripts" && asks(m, &RULES))).partition(|(p, _, core)| *core && !(*p == "sidePanel" && popup));
    let words = |v: Vec<&(&str, &'static str, bool)>| v.iter().map(|x| x.1).collect();
    (words(core), words(rest))
}

/// What to know before adding this extension, and whether it will probably not work at all.
fn limits(m: &NSDictionary<NSString, AnyObject>) -> (bool, Vec<String>) {
    let (core, rest) = missing(m);
    let mut v = vec![];
    if !core.is_empty() {
        v.push(format!("This extension will probably not work in Brume. It relies on features that WebKit, the engine Brume runs on, does not have: {}.", [core.as_slice(), &rest].concat().join(", ")));
    } else if !rest.is_empty() {
        v.push(format!("Parts of this extension may not work. WebKit, the engine Brume runs on, does not give extensions: {}.", rest.join(", ")));
    }
    // A blocker that blocks nothing must not be mistaken for protection.
    if asks(m, &["webRequestBlocking"]) {
        v.push("This package will not be able to block or change what sites load: it relies on a feature WebKit does not have. If the extension has a Chrome version, that one may work: Privacy Badger's and Decentraleyes' do, and uBlock Origin Lite replaces uBlock Origin.".into());
    } else if !asks(m, &RULES) && ["browser_specific_settings", "applications"].iter().any(|k| dict(m, k).is_some_and(|d| d.objectForKey(&ns("gecko")).is_some())) {
        // Packages with rules are made for both.
        v.push("This package was made for Firefox. If something does not work, try the Chrome version of the extension.".into());
    }
    (!core.is_empty(), v)
}

/// The window an extension's request is about. Extensions not allowed in private windows never reach one.
fn target(c: &WKWebExtensionContext, asked: Option<&WinP>) -> Option<Rc<Win>> {
    let ok = |w: &Rc<Win>| !w.private || unsafe { c.hasAccessToPrivateData() };
    let all = app().wins();
    let named = asked.and_then(|p| all.iter().find(|w| std::ptr::addr_eq(Retained::as_ptr(&app().ext.window(w.id)), p as *const WinP)).cloned());
    named.or_else(|| app().front()).filter(ok).or_else(|| all.into_iter().rev().find(ok))
}

/// Unpacks a package beside itself, to be used from the next start on. The folder appears only once complete.
fn unpack(zip: &Path, folder: &Path, help: bool) {
    let tmp = folder.with_extension("tmp");
    let _ = std::fs::remove_dir_all(&tmp);
    // Links could lead out of the folder, so a package holding one stays an archive.
    fn plain(d: &Path) -> bool {
        std::fs::read_dir(d).is_ok_and(|mut l| l.all(|e| e.is_ok_and(|e| e.file_type().is_ok_and(|t| t.is_file() || t.is_dir() && plain(&e.path())))))
    }
    let ok = std::process::Command::new("/usr/bin/unzip").arg("-qq").arg(zip).arg("-d").arg(&tmp).stdin(std::process::Stdio::null()).status().is_ok_and(|s| s.success());
    // The archive is gone if the extension was removed meanwhile.
    if !(ok && plain(&tmp) && (!help || adapt(&tmp).is_some()) && zip.exists() && std::fs::rename(&tmp, folder).is_ok()) {
        let _ = std::fs::remove_dir_all(&tmp);
    }
}

fn dir() -> PathBuf {
    let d = store::dir().join("Extensions");
    let _ = std::fs::create_dir_all(&d);
    d
}

impl Extensions {
    pub fn new() -> Self {
        let del: Retained<ExtDelegate> = unsafe { msg_send![super(ExtDelegate::alloc(mtm()).set_ivars(())), init] };
        let controller = unsafe {
            let conf = WKWebExtensionControllerConfiguration::defaultConfiguration(mtm());
            // Extension pages only: packages are built for Chrome, and some (Bitwarden) fail on Safari's name
            // because they then expect their own Mac app. Sites never see this.
            let web = conf.webViewConfiguration();
            web.setApplicationNameForUserAgent(Some(&ns("Chrome/143.0.0.0 Safari/537.36")));
            conf.setWebViewConfiguration(Some(&web));
            let c = WKWebExtensionController::initWithConfiguration(WKWebExtensionController::alloc(mtm()), &conf);
            c.setDelegate(Some(ProtocolObject::from_ref(&*del)));
            c
        };
        Extensions { controller, _del: del, recs: RefCell::new(store::load("extensions.json").unwrap_or_default()), ctx: RefCell::default(), tabs: RefCell::default(), wins: RefCell::default(), errors: RefCell::default() }
    }

    fn save(&self) {
        store::save("extensions.json", &*self.recs.borrow());
    }
    pub fn recs(&self) -> Vec<Rec> {
        self.recs.borrow().clone()
    }
    /// Loaded extensions, for the sidebar.
    pub fn list(&self) -> Vec<Item> {
        let c = self.ctx.borrow();
        self.recs.borrow().iter().filter(|r| c.contains_key(&r.id)).map(|r| Item { id: r.id.clone(), name: r.name.clone() }).collect()
    }
    /// Why an extension that is on will probably not work.
    pub fn trouble(&self, id: &str) -> Option<String> {
        let m = unsafe { self.get(id)?.webExtension().manifest() };
        let (core, _) = missing(&m);
        (!core.is_empty()).then(|| format!("Will probably not work in Brume. WebKit does not have: {}.", core.join(", ")))
    }
    fn get(&self, id: &str) -> Option<Retained<WKWebExtensionContext>> {
        self.ctx.borrow().get(id).cloned()
    }
    pub fn context_for(&self, u: &str) -> Option<Retained<WKWebExtensionContext>> {
        unsafe { self.controller.extensionContextForURL(&*url(u)?) }
    }

    /// Lets extensions' rules redirect requests and change headers on the sites they were allowed on.
    /// Blocking needs none of this.
    pub fn allow_rules(&self, p: &WKWebpagePreferences) {
        // Not in Apple's documentation; without it such rules are skipped.
        let ctx = self.ctx.borrow().clone();
        if ctx.is_empty() || !p.respondsToSelector(objc2::sel!(_setActiveContentRuleListActionPatterns:)) {
            return;
        }
        let (mut ids, mut sites) = (vec![], vec![]);
        for (id, c) in &ctx {
            unsafe {
                if ["declarativeNetRequest", "declarativeNetRequestWithHostAccess"].iter().any(|n| c.hasPermission(&ns(n))) {
                    ids.push(ns(id));
                    let l: Vec<_> = c.currentPermissionMatchPatterns().iter().flat_map(|m| patterns(&m.string().to_string())).map(|s| ns(&s)).collect();
                    sites.push(NSSet::from_retained_slice(&l));
                }
            }
        }
        let ids: Vec<&NSString> = ids.iter().map(|i| &**i).collect();
        let d = NSDictionary::from_retained_objects(&ids, &sites);
        let _: () = unsafe { msg_send![p, _setActiveContentRuleListActionPatterns: &*d] };
    }

    pub fn load_all(&self) {
        for r in self.recs().into_iter().filter(|r| r.enabled) {
            self.load(r);
        }
    }

    fn open_file(path: &Path, done: impl Fn(Result<Retained<WKWebExtension>, String>) + 'static) {
        let u = NSURL::fileURLWithPath(&ns(&path.to_string_lossy()));
        let b = RcBlock::new(move |x: *mut WKWebExtension, e: *mut NSError| {
            done(match unsafe { Retained::retain(x) } {
                Some(x) => Ok(x),
                None => Err(unsafe { e.as_ref() }.map(|e| e.localizedDescription().to_string()).unwrap_or("It could not be read.".into())),
            })
        });
        unsafe { WKWebExtension::extensionWithResourceBaseURL_completionHandler(&u, &b, mtm()) };
    }

    fn load(&self, r: Rec) {
        self.open(r, false)
    }
    fn open(&self, r: Rec, tried: bool) {
        // WebKit takes an unpacked folder far quicker than an archive.
        let folder = dir().join(&r.id);
        let ready = folder.is_dir();
        // Follows changes in newer versions of Brume.
        let compat = folder.join(COMPAT_FILE);
        if compat.exists() && std::fs::read_to_string(&compat).is_ok_and(|s| s != COMPAT) {
            let _ = std::fs::write(&compat, COMPAT);
        }
        Self::open_file(&if ready { folder.clone() } else { dir().join(&r.file) }, move |x| {
            let zip = dir().join(&r.file);
            if !tried && !compat.exists() && x.as_ref().is_ok_and(|x| { let m = unsafe { x.manifest() }; needs_help(&m) }) {
                // This one only works unpacked and adapted, so it waits for that.
                let (r, folder) = (r.clone(), folder.clone());
                std::thread::spawn(move || {
                    let _ = std::fs::remove_dir_all(&folder);
                    unpack(&zip, &folder, true);
                    on_main(move || {
                        // It may have been removed or turned off meanwhile.
                        let me = &app().ext;
                        if me.recs().iter().any(|q| q.id == r.id && q.enabled) && me.get(&r.id).is_none() {
                            me.open(r.clone(), true)
                        } else {
                            app().loaded(1)
                        }
                    })
                });
                return;
            }
            if !ready && x.is_ok() {
                let folder = folder.clone();
                later(5.0, move || {
                    let (zip, folder) = (zip.clone(), folder.clone());
                    std::thread::spawn(move || unpack(&zip, &folder, false));
                });
            }
            let me = &app().ext;
            match x.and_then(|x| me.start(&r, &x)) {
                Ok(()) => {
                    me.errors.borrow_mut().remove(&r.id);
                }
                Err(e) => {
                    eprintln!("extension {}: {e}", r.name);
                    me.errors.borrow_mut().insert(r.id.clone(), e);
                }
            }
            app().loaded(1);
            for w in app().wins() {
                w.refresh(false);
                // Tabs showing this extension's pages could not open before it was loaded.
                w.layout(false);
            }
        });
    }

    fn start(&self, r: &Rec, x: &WKWebExtension) -> Result<(), String> {
        unsafe {
            let c = WKWebExtensionContext::contextForExtension(x);
            // Fixed names, so its storage and page addresses survive a restart.
            c.setUniqueIdentifier(&ns(&r.id));
            if let Some(u) = url(&format!("webkit-extension://{}/", r.id.to_lowercase())) {
                c.setBaseURL(&u);
            }
            c.setInspectable(true);
            c.setHasAccessToPrivateData(r.private);
            let yes = WKWebExtensionContextPermissionStatus::GrantedExplicitly;
            for p in x.requestedPermissions().iter() {
                c.setPermissionStatus_forPermission(yes, &p);
            }
            for p in x.allRequestedMatchPatterns().iter() {
                c.setPermissionStatus_forMatchPattern(yes, &p);
            }
            for p in &r.perms {
                c.setPermissionStatus_forPermission(yes, &ns(p));
            }
            for h in &r.hosts {
                if let Some(p) = WKWebExtensionMatchPattern::matchPatternWithString(&ns(h), mtm()) {
                    c.setPermissionStatus_forMatchPattern(yes, &p);
                }
            }
            self.controller.loadExtensionContext_error(&c).map_err(|e| e.localizedDescription().to_string())?;
            for e in c.errors().iter() {
                eprintln!("extension {}: {}", r.name, e.localizedDescription());
            }
            if x.hasBackgroundContent() {
                let name = r.name.clone();
                let b = RcBlock::new(move |e: *mut NSError| if let Some(e) = e.as_ref() { eprintln!("extension {name}, background: {}", e.localizedDescription()) });
                c.loadBackgroundContentWithCompletionHandler(&b);
            }
            self.ctx.borrow_mut().insert(r.id.clone(), c);
        }
        Ok(())
    }

    /// Checks a package and asks before adding it. The file itself is left alone.
    pub fn offer_install(&self, w: &Rc<Win>, path: PathBuf, from: &str) {
        let from = if from.is_empty() { String::new() } else { format!("Downloaded from {from}. ") };
        let fail = |w: &Rc<Win>, e: &str| ask(&w.ns, "This extension can't be added", e, &["OK"], None, |_, _| {});
        let bytes = match std::fs::read(&path) {
            Ok(b) => b,
            Err(e) => return fail(w, &e.to_string()),
        };
        let Some(zip) = unwrap_crx(&bytes) else { return fail(w, "The file is not an extension package (.zip, .xpi or .crx).") };
        let id = NSUUID::new().UUIDString().to_string();
        let file = format!("{id}.zip");
        let dest = dir().join(&file);
        if let Err(e) = std::fs::write(&dest, zip) {
            return fail(w, &e.to_string());
        }
        let win = w.id;
        Self::open_file(&dest.clone(), move |x| {
            let Some(w) = app().win(win) else { return };
            let x = match x {
                Ok(x) => x,
                Err(e) => {
                    let _ = std::fs::remove_file(&dest);
                    return ask(&w.ns, "This extension can't be added", &e, &["OK"], None, |_, _| {});
                }
            };
            let s = |v: Option<Retained<NSString>>| v.map(|s| s.to_string()).unwrap_or_default();
            let name = s(unsafe { x.displayName() });
            let version = s(unsafe { x.displayVersion() });
            let all = unsafe { x.allRequestedMatchPatterns() }.iter().any(|p| unsafe { p.matchesAllHosts() });
            let mut hosts: Vec<String> = unsafe { x.allRequestedMatchPatterns() }.iter().filter_map(|p| unsafe { p.host() }.map(|h| h.to_string())).collect();
            hosts.sort();
            hosts.dedup();
            let mut perms: Vec<String> = unsafe { x.requestedPermissions() }.iter().map(|p| p.to_string()).collect();
            perms.sort();
            let access = if all { "It can read and change every site you visit.".into() } else if hosts.is_empty() { "It asks for no site access.".to_string() } else { format!("It can read and change: {}{}.", hosts.iter().take(8).cloned().collect::<Vec<_>>().join(", "), if hosts.len() > 8 { format!(", and {} more", hosts.len() - 8) } else { String::new() }) };
            let m = unsafe { x.manifest() };
            let (broken, warn) = limits(&m);
            let warn: String = warn.iter().map(|w| format!("{w}\n\n")).collect();
            let body = format!("{warn}{from}Version {version}\n\n{access}\n\nIt uses: {}.", if perms.is_empty() { "nothing else".into() } else { perms.join(", ") });
            let rec = Rec { id: id.clone(), name: name.clone(), version, file: file.clone(), enabled: true, ..Default::default() };
            let dest = dest.clone();
            ask(&w.ns, &format!("Add {name}?"), &body, &[if broken { "Add Anyway" } else { "Add Extension" }, "Cancel"], None, move |i, _| {
                if i != 0 {
                    let _ = std::fs::remove_file(&dest);
                    return;
                }
                let me = &app().ext;
                me.recs.borrow_mut().push(rec.clone());
                me.save();
                me.load(rec.clone());
                if let Some(w) = app().win(win) { w.toast(&format!("{} added", rec.name)) }
            });
        });
    }

    /// Gets another browser's extensions ready, then asks once before adding them all. Returns how many it looks at.
    pub fn import(&self, w: &Rc<Win>, list: Vec<Addon>) -> usize {
        #[derive(Default)]
        struct Found {
            left: usize,
            recs: Vec<Rec>,
            all: usize,
            swapped: Vec<String>,
            limited: Vec<String>,
            broken: Vec<String>,
            failed: Vec<String>,
        }
        let list: Vec<Addon> = list.into_iter().filter(|a| a.id != APPLE).collect();
        let count = list.len();
        if count == 0 {
            return 0;
        }
        w.toast("Getting your extensions ready\u{2026}");
        let win = w.id;
        let found = Rc::new(RefCell::new(Found { left: list.len(), ..Default::default() }));
        let next = {
            let found = found.clone();
            Rc::new(move || {
                found.borrow_mut().left -= 1;
                if found.borrow().left > 0 {
                    return;
                }
                let mut f = found.take();
                f.recs.sort_by_key(|r| r.name.to_lowercase());
                let drop_all = |v: &[Rec]| v.iter().for_each(|r| { let _ = std::fs::remove_file(dir().join(&r.file)); });
                let Some(w) = app().win(win) else { return drop_all(&f.recs) };
                let failed = if f.failed.is_empty() { String::new() } else { format!("\n\nCould not be read or downloaded: {}.", f.failed.join(", ")) };
                if f.recs.is_empty() {
                    if !failed.is_empty() {
                        ask(&w.ns, "No extensions were added", failed.trim(), &["OK"], None, |_, _| {});
                    }
                    return;
                }
                let names = f.recs.iter().map(|r| r.name.as_str()).collect::<Vec<_>>().join(", ");
                let mut body = format!("{names}.\n\n{} of them can read and change every site you visit. They start fresh, without the settings and sign-ins they had in Zen.", f.all);
                if !f.swapped.is_empty() {
                    body += &format!("\n\nIn their Chrome versions, because the Firefox ones cannot block anything here: {}.", f.swapped.join(", "));
                }
                if !f.limited.is_empty() {
                    body += &format!("\n\nWill not be able to block or change what sites load: {}.", f.limited.join(", "));
                }
                if !f.broken.is_empty() {
                    body += &format!("\n\nWill probably not work in Brume, because WebKit lacks features they rely on: {}.", f.broken.join(", "));
                }
                body += &failed;
                let n = f.recs.len();
                let title = if n == 1 { "Add 1 extension from Zen?".to_string() } else { format!("Add {n} extensions from Zen?") };
                ask(&w.ns, &title, &body, &[if n == 1 { "Add Extension" } else { "Add Extensions" }, "Cancel"], None, move |i, _| {
                    if i != 0 {
                        return drop_all(&f.recs);
                    }
                    let me = &app().ext;
                    me.recs.borrow_mut().extend(f.recs.iter().cloned());
                    me.save();
                    f.recs.iter().filter(|r| r.enabled).for_each(|r| me.load(r.clone()));
                    if let Some(w) = app().win(win) { w.toast(&format!("{n} added")) }
                });
            })
        };
        for a in list {
            let swap = FOR_WEBKIT.iter().find(|s| s.0 == a.id).map(|s| s.1);
            let (found, next, file) = (found.clone(), next.clone(), a.file.clone());
            let read = move |b: Option<Vec<u8>>| {
                let id = NSUUID::new().UUIDString().to_string();
                let file = format!("{id}.zip");
                let dest = dir().join(&file);
                if !b.as_deref().and_then(unwrap_crx).is_some_and(|z| std::fs::write(&dest, z).is_ok()) {
                    found.borrow_mut().failed.push(a.name.clone());
                    return next();
                }
                let (found, next, given, enabled) = (found.clone(), next.clone(), a.name.clone(), a.enabled);
                Self::open_file(&dest.clone(), move |x| {
                    let Ok(x) = x else {
                        let _ = std::fs::remove_file(&dest);
                        found.borrow_mut().failed.push(given.clone());
                        return next();
                    };
                    let s = |v: Option<Retained<NSString>>| v.map(|s| s.to_string()).unwrap_or_default();
                    let (name, version, manifest) = unsafe { (s(x.displayName()), s(x.displayVersion()), x.manifest()) };
                    // ponytail: known by name, so one renamed by its maker would be offered again.
                    if app().ext.recs.borrow().iter().any(|r| r.name == name) {
                        let _ = std::fs::remove_file(&dest);
                        return next();
                    }
                    {
                        let mut f = found.borrow_mut();
                        f.all += unsafe { x.allRequestedMatchPatterns() }.iter().any(|p| unsafe { p.matchesAllHosts() }) as usize;
                        if swap.is_some() {
                            f.swapped.push(name.clone());
                        } else if asks(&manifest, &["webRequestBlocking"]) {
                            f.limited.push(name.clone());
                        }
                        if limits(&manifest).0 {
                            f.broken.push(name.clone());
                        }
                        f.recs.push(Rec { id: id.clone(), name, version, file: file.clone(), enabled, ..Default::default() });
                    }
                    next()
                });
            };
            match swap.and_then(|s| url(&crate::address::store_package(s))) {
                Some(u) => fetch(&u, 200_000_000, read),
                None => read(std::fs::read(file).ok()),
            }
        }
        count
    }

    pub fn pick_file(&self, w: &Rc<Win>) {
        let p = NSOpenPanel::openPanel(mtm());
        p.setMessage(Some(&ns("Choose an extension package: .zip, .xpi or .crx")));
        let (q, win) = (p.clone(), w.id);
        let b = RcBlock::new(move |r: NSModalResponse| {
            if r != NSModalResponseOK { return }
            let Some(f) = q.URL().and_then(|u| u.path()) else { return };
            let f = PathBuf::from(f.to_string());
            // Lets the open panel close before the next sheet appears.
            later(0.4, move || if let Some(w) = app().win(win) { app().ext.offer_install(&w, f.clone(), "") });
        });
        p.beginSheetModalForWindow_completionHandler(&w.ns, &b);
    }

    fn unload(&self, id: &str) {
        let c = self.ctx.borrow_mut().remove(id);
        if let Some(c) = c
            && let Err(e) = unsafe { self.controller.unloadExtensionContext_error(&c) }
        {
            eprintln!("unloading: {}", e.localizedDescription());
        }
        app().wins().iter().for_each(|w| w.refresh(false));
    }
    pub fn set_enabled(&self, id: &str, on: bool) {
        let r = {
            let mut v = self.recs.borrow_mut();
            let Some(r) = v.iter_mut().find(|r| r.id == id) else { return };
            r.enabled = on;
            r.clone()
        };
        self.save();
        match (on, self.get(id).is_some()) {
            (true, false) => self.load(r),
            (false, true) => self.unload(id),
            _ => {}
        }
    }
    pub fn set_private(&self, id: &str, on: bool) {
        if let Some(r) = self.recs.borrow_mut().iter_mut().find(|r| r.id == id) {
            r.private = on;
        }
        self.save();
        if let Some(c) = self.get(id) {
            unsafe { c.setHasAccessToPrivateData(on) };
        }
    }
    pub fn remove(&self, id: &str) {
        self.unload(id);
        let mut v = self.recs.borrow_mut();
        if let Some(i) = v.iter().position(|r| r.id == id) {
            let r = v.remove(i);
            let _ = std::fs::remove_file(dir().join(&r.file));
            let _ = std::fs::remove_dir_all(dir().join(&r.id));
        }
        drop(v);
        self.save();
    }
    pub fn options(&self, w: &Rc<Win>, id: &str) {
        match self.get(id).and_then(|c| unsafe { c.optionsPageURL() }) {
            Some(u) => {
                w.open(&url_str(&u), None, true);
            }
            None => w.toast("This extension has no options page"),
        }
    }

    // --- toolbar buttons ---

    fn active_tab(&self, w: &Rc<Win>) -> Option<Retained<ExtTab>> {
        Some(self.tab(w.id, w.active()?))
    }
    pub fn click(&self, w: &Rc<Win>, id: &str) {
        let Some(c) = self.get(id) else { return };
        let t = self.active_tab(w);
        let p: Option<&TabP> = t.as_ref().map(|t| ProtocolObject::from_ref(&**t));
        unsafe { c.performActionForTab(p) };
    }
    pub fn paint_button(&self, w: &Rc<Win>, id: &str, b: &Btn) {
        let Some(c) = self.get(id) else { return };
        let t = self.active_tab(w);
        let p: Option<&TabP> = t.as_ref().map(|t| ProtocolObject::from_ref(&**t));
        unsafe {
            let Some(a) = c.actionForTab(p) else { return };
            let size = CGSize::new(18.0, 18.0);
            if let Some(i) = a.iconForSize(size).or_else(|| c.webExtension().iconForSize(size)) {
                b.set_image(Some(&i), false);
            }
            b.set_badge(&a.badgeText().to_string());
            b.set_enabled(a.isEnabled());
        }
    }
    pub fn menu(&self, win: u64, id: &str) -> Retained<NSMenu> {
        let m = menu("");
        let Some(w) = app().win(win) else { return m };
        if let Some(c) = self.get(id) {
            let t = self.active_tab(&w);
            let p: Option<&TabP> = t.as_ref().map(|t| ProtocolObject::from_ref(&**t));
            if let Some(a) = unsafe { c.actionForTab(p) } {
                for i in unsafe { a.menuItems() }.iter() {
                    m.addItem(&i);
                }
                if m.numberOfItems() > 0 {
                    m.addItem(&NSMenuItem::separatorItem(mtm()));
                }
            }
        }
        let (a, b) = (id.to_string(), id.to_string());
        m.addItem(&plain("Options", move || if let Some(w) = app().win(win) { app().ext.options(&w, &a) }));
        m.addItem(&plain("Turn Off", move || app().ext.set_enabled(&b, false)));
        m.addItem(&plain("Manage Extensions", move || if let Some(w) = app().win(win) { w.show_page("extensions") }));
        m.addItem(&plain("Hide Extension Icons", || Self::show_icons(false)));
        m
    }
    fn show_icons(on: bool) {
        app().settings.borrow_mut().ext_icons = on;
        app().settings_changed();
    }
    /// All extensions in one menu, for when their icons are hidden.
    pub fn all(&self, w: &Rc<Win>) -> Retained<NSMenu> {
        let m = menu("");
        let win = w.id;
        let t = self.active_tab(w);
        let p: Option<&TabP> = t.as_ref().map(|t| ProtocolObject::from_ref(&**t));
        for x in self.list() {
            let Some(c) = self.get(&x.id) else { continue };
            let i = plain(&x.name, move || if let Some(w) = app().win(win) { app().ext.click(&w, &x.id) });
            unsafe {
                let a = c.actionForTab(p);
                let size = CGSize::new(16.0, 16.0);
                if let Some(g) = a.as_ref().and_then(|a| a.iconForSize(size)).or_else(|| c.webExtension().iconForSize(size)) {
                    // A copy, as the original belongs to the extension.
                    let g = g.copy();
                    g.setSize(size);
                    i.setImage(Some(&g));
                }
                i.setEnabled(a.is_some_and(|a| a.isEnabled()));
            }
            m.addItem(&i);
        }
        m.addItem(&NSMenuItem::separatorItem(mtm()));
        m.addItem(&plain("Manage Extensions", move || if let Some(w) = app().win(win) { w.show_page("extensions") }));
        m.addItem(&plain("Show Extension Icons", || Self::show_icons(true)));
        m
    }
    /// Gives extensions a chance at a keyboard shortcut.
    pub fn key(&self, e: &NSEvent) -> bool {
        let c: Vec<_> = self.ctx.borrow().values().cloned().collect();
        c.iter().any(|c| unsafe { c.performCommandForEvent(e) })
    }

    // --- telling extensions about tabs ---

    pub fn tab(&self, win: u64, id: Id) -> Retained<ExtTab> {
        self.tabs
            .borrow_mut()
            .entry((win, id))
            .or_insert_with(|| {
                let this = ExtTab::alloc(mtm()).set_ivars((win, Cell::new(id)));
                unsafe { msg_send![super(this), init] }
            })
            .clone()
    }
    pub fn window(&self, win: u64) -> Retained<ExtWin> {
        self.wins
            .borrow_mut()
            .entry(win)
            .or_insert_with(|| {
                let this = ExtWin::alloc(mtm()).set_ivars(win);
                unsafe { msg_send![super(this), init] }
            })
            .clone()
    }
    pub fn window_opened(&self, w: &Win) {
        let x = self.window(w.id);
        unsafe { self.controller.didOpenWindow(ProtocolObject::from_ref(&*x)) };
        for id in w.s.borrow().visual_order(w.s.borrow().ws) {
            let t = self.tab(w.id, id);
            unsafe { self.controller.didOpenTab(ProtocolObject::from_ref(&*t)) };
        }
    }
    pub fn window_closed(&self, w: &Win) {
        let x = self.window(w.id);
        unsafe { self.controller.didCloseWindow(ProtocolObject::from_ref(&*x)) };
        self.wins.borrow_mut().remove(&w.id);
        self.tabs.borrow_mut().retain(|k, _| k.0 != w.id);
    }
    pub fn window_focused(&self, w: &Win) {
        let x = self.window(w.id);
        unsafe { self.controller.didFocusWindow(Some(ProtocolObject::from_ref(&*x))) };
    }
    pub fn tab_opened(&self, w: &Win, id: Id) {
        let t = self.tab(w.id, id);
        unsafe { self.controller.didOpenTab(ProtocolObject::from_ref(&*t)) };
    }
    pub fn tab_closed(&self, w: &Win, id: Id) {
        let t = self.tab(w.id, id);
        unsafe { self.controller.didCloseTab_windowIsClosing(ProtocolObject::from_ref(&*t), false) };
        self.tabs.borrow_mut().remove(&(w.id, id));
    }
    pub fn tab_activated(&self, w: &Win, id: Id, old: Option<Id>) {
        let t = self.tab(w.id, id);
        let o = old.filter(|o| w.s.borrow().tab(*o).is_some()).map(|o| self.tab(w.id, o));
        let p: Option<&TabP> = o.as_ref().map(|t| ProtocolObject::from_ref(&**t));
        unsafe { self.controller.didActivateTab_previousActiveTab(ProtocolObject::from_ref(&*t), p) };
    }
    pub fn tab_changed(&self, w: &Win, id: Id, what: WKWebExtensionTabChangedProperties) {
        // A preview is not a tab yet, so extensions have not heard of it.
        if w.s.borrow().tab(id).is_none() {
            return;
        }
        let t = self.tab(w.id, id);
        unsafe { self.controller.didChangeTabProperties_forTab(what, ProtocolObject::from_ref(&*t)) };
    }

    fn id_of(&self, c: &WKWebExtensionContext) -> String {
        unsafe { c.uniqueIdentifier() }.to_string()
    }
    /// Remembers permissions granted while running, so they are not asked again.
    fn remember(&self, id: &str, perms: Vec<String>, hosts: Vec<String>) {
        if let Some(r) = self.recs.borrow_mut().iter_mut().find(|r| r.id == id) {
            r.perms.extend(perms);
            r.hosts.extend(hosts);
        }
        self.save();
    }
}

type Done = DynBlock<dyn Fn(*mut NSError)>;
fn ok(h: &Done) {
    h.call((std::ptr::null_mut(),))
}

define_class!(
    /// A tab as extensions see it.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "BrumeExtTab"]
    #[ivars = (u64, Cell<Id>)]
    pub struct ExtTab;
    unsafe impl NSObjectProtocol for ExtTab {}
    unsafe impl WKWebExtensionTab for ExtTab {
        #[unsafe(method_id(windowForWebExtensionContext:))]
        fn window(&self, _c: &WKWebExtensionContext) -> Option<Retained<WinP>> {
            app().win(self.ivars().0).map(|w| ProtocolObject::from_retained(app().ext.window(w.id)))
        }
        #[unsafe(method(indexInWindowForWebExtensionContext:))]
        fn index(&self, _c: &WKWebExtensionContext) -> usize {
            self.on(|w, id| { let s = w.s.borrow(); s.visual_order(s.ws).iter().position(|t| *t == id) }).flatten().unwrap_or(usize::MAX >> 1)
        }
        #[unsafe(method_id(webViewForWebExtensionContext:))]
        fn web(&self, _c: &WKWebExtensionContext) -> Option<Retained<WKWebView>> {
            self.on(|w, id| w.live(id).filter(|l| l.kind != crate::web::Kind::Internal).map(|l| l.web.clone())).flatten()
        }
        #[unsafe(method_id(titleForWebExtensionContext:))]
        fn title(&self, _c: &WKWebExtensionContext) -> Option<Retained<NSString>> {
            self.on(|w, id| w.s.borrow().tab(id).map(|t| ns(t.label()))).flatten()
        }
        #[unsafe(method_id(urlForWebExtensionContext:))]
        fn url(&self, _c: &WKWebExtensionContext) -> Option<Retained<NSURL>> {
            self.on(|w, id| w.tab_url(id).and_then(|u| url(&u))).flatten()
        }
        #[unsafe(method(isPinnedForWebExtensionContext:))]
        fn pinned(&self, _c: &WKWebExtensionContext) -> bool {
            self.on(|w, id| w.s.borrow().tab(id).is_some_and(|t| t.section != Section::Normal)).unwrap_or(false)
        }
        #[unsafe(method(isPlayingAudioForWebExtensionContext:))]
        fn audio(&self, _c: &WKWebExtensionContext) -> bool {
            self.on(|w, id| w.live(id).is_some_and(|l| l.audio.get())).unwrap_or(false)
        }
        #[unsafe(method(isLoadingCompleteForWebExtensionContext:))]
        fn loaded(&self, _c: &WKWebExtensionContext) -> bool {
            self.on(|w, id| w.live(id).is_none_or(|l| !unsafe { l.web.isLoading() })).unwrap_or(true)
        }
        #[unsafe(method(isSelectedForWebExtensionContext:))]
        fn selected(&self, _c: &WKWebExtensionContext) -> bool {
            self.on(|w, id| w.active() == Some(id)).unwrap_or(false)
        }
        #[unsafe(method(shouldGrantPermissionsOnUserGestureForWebExtensionContext:))]
        fn gesture(&self, _c: &WKWebExtensionContext) -> bool { true }
        #[unsafe(method(loadURL:forWebExtensionContext:completionHandler:))]
        fn load(&self, u: &NSURL, _c: &WKWebExtensionContext, h: &Done) {
            self.on(|w, id| w.navigate(id, &url_str(u)));
            ok(h)
        }
        #[unsafe(method(reloadFromOrigin:forWebExtensionContext:completionHandler:))]
        fn reload(&self, hard: bool, _c: &WKWebExtensionContext, h: &Done) {
            self.on(|w, id| if let Some(l) = w.live(id) { unsafe { if hard { l.web.reloadFromOrigin() } else { l.web.reload() } }; });
            ok(h)
        }
        #[unsafe(method(activateForWebExtensionContext:completionHandler:))]
        fn activate(&self, _c: &WKWebExtensionContext, h: &Done) {
            self.on(|w, id| w.select(id));
            ok(h)
        }
        #[unsafe(method(closeForWebExtensionContext:completionHandler:))]
        fn close(&self, _c: &WKWebExtensionContext, h: &Done) {
            self.on(|w, id| w.close_tab(id, true));
            ok(h)
        }
    }
);
impl ExtTab {
    fn on<T>(&self, f: impl FnOnce(&Rc<Win>, Id) -> T) -> Option<T> {
        app().win(self.ivars().0).map(|w| f(&w, self.ivars().1.get()))
    }
}

define_class!(
    /// A window as extensions see it.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "BrumeExtWindow"]
    #[ivars = u64]
    pub struct ExtWin;
    unsafe impl NSObjectProtocol for ExtWin {}
    unsafe impl WKWebExtensionWindow for ExtWin {
        #[unsafe(method_id(tabsForWebExtensionContext:))]
        fn tabs(&self, _c: &WKWebExtensionContext) -> Retained<NSArray<TabP>> {
            let ids = app().win(*self.ivars()).map(|w| { let s = w.s.borrow(); s.visual_order(s.ws) }).unwrap_or_default();
            let v: Vec<Retained<TabP>> = ids.into_iter().map(|t| ProtocolObject::from_retained(app().ext.tab(*self.ivars(), t))).collect();
            NSArray::from_retained_slice(&v)
        }
        #[unsafe(method_id(activeTabForWebExtensionContext:))]
        fn active(&self, _c: &WKWebExtensionContext) -> Option<Retained<TabP>> {
            let id = app().win(*self.ivars()).and_then(|w| w.active());
            id.map(|id| ProtocolObject::from_retained(app().ext.tab(*self.ivars(), id)))
        }
        #[unsafe(method(isPrivateForWebExtensionContext:))]
        fn private(&self, _c: &WKWebExtensionContext) -> bool {
            app().win(*self.ivars()).is_some_and(|w| w.private)
        }
        #[unsafe(method(frameForWebExtensionContext:))]
        fn frame(&self, _c: &WKWebExtensionContext) -> CGRect {
            app().win(*self.ivars()).map(|w| w.ns.frame()).unwrap_or(rect(0.0, 0.0, 0.0, 0.0))
        }
        #[unsafe(method(focusForWebExtensionContext:completionHandler:))]
        fn focus(&self, _c: &WKWebExtensionContext, h: &Done) {
            if let Some(w) = app().win(*self.ivars()) { w.ns.makeKeyAndOrderFront(None) }
            ok(h)
        }
    }
);

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "BrumeExtDelegate"]
    #[ivars = ()]
    pub struct ExtDelegate;
    unsafe impl NSObjectProtocol for ExtDelegate {}
    unsafe impl WKWebExtensionControllerDelegate for ExtDelegate {
        #[unsafe(method_id(webExtensionController:openWindowsForExtensionContext:))]
        fn windows(&self, _x: &WKWebExtensionController, _c: &WKWebExtensionContext) -> Retained<NSArray<WinP>> {
            let front = app().front().map(|w| w.id);
            let mut ids: Vec<u64> = app().wins().iter().map(|w| w.id).collect();
            ids.sort_by_key(|i| Some(*i) != front);
            let v: Vec<Retained<WinP>> = ids.into_iter().map(|i| ProtocolObject::from_retained(app().ext.window(i))).collect();
            NSArray::from_retained_slice(&v)
        }
        #[unsafe(method_id(webExtensionController:focusedWindowForExtensionContext:))]
        fn focused(&self, _x: &WKWebExtensionController, _c: &WKWebExtensionContext) -> Option<Retained<WinP>> {
            app().front().map(|w| ProtocolObject::from_retained(app().ext.window(w.id)))
        }
        #[unsafe(method(webExtensionController:openNewTabUsingConfiguration:forExtensionContext:completionHandler:))]
        fn new_tab(&self, _x: &WKWebExtensionController, k: &WKWebExtensionTabConfiguration, c: &WKWebExtensionContext, h: &DynBlock<dyn Fn(*mut TabP, *mut NSError)>) {
            let Some(w) = target(c, unsafe { k.window() }.as_deref()) else { return h.call((std::ptr::null_mut(), std::ptr::null_mut())) };
            let u = unsafe { k.url() }.map(|u| url_str(&u)).unwrap_or("about:blank".into());
            let id = w.open(&u, None, unsafe { k.shouldBeActive() });
            if unsafe { k.shouldBePinned() } { w.s.borrow_mut().place(id, Section::Pinned, None, None) }
            let t: Retained<TabP> = ProtocolObject::from_retained(app().ext.tab(w.id, id));
            h.call((Retained::as_ptr(&t) as *mut _, std::ptr::null_mut()));
        }
        // ponytail: extension pop-out windows open as tabs; give them real windows if an extension needs the size.
        #[unsafe(method(webExtensionController:openNewWindowUsingConfiguration:forExtensionContext:completionHandler:))]
        fn new_window(&self, _x: &WKWebExtensionController, k: &WKWebExtensionWindowConfiguration, c: &WKWebExtensionContext, h: &DynBlock<dyn Fn(*mut WinP, *mut NSError)>) {
            let private = unsafe { k.shouldBePrivate() };
            let w = if private && !unsafe { c.hasAccessToPrivateData() } {
                None
            } else {
                // A private request gets a private window, and the other way round.
                target(c, None).filter(|w| w.private == private).or_else(|| app().wins().into_iter().rev().find(|w| w.private == private)).or_else(|| Some(if private { app().new_window(true, None, None) } else { app().reopen_window() }))
            };
            let Some(w) = w else { return h.call((std::ptr::null_mut(), std::ptr::null_mut())) };
            for u in unsafe { k.tabURLs() }.iter() { w.open(&url_str(&u), None, true); }
            let p: Retained<WinP> = ProtocolObject::from_retained(app().ext.window(w.id));
            h.call((Retained::as_ptr(&p) as *mut _, std::ptr::null_mut()));
        }
        #[unsafe(method(webExtensionController:openOptionsPageForExtensionContext:completionHandler:))]
        fn options(&self, _x: &WKWebExtensionController, c: &WKWebExtensionContext, h: &Done) {
            if let Some(w) = app().front() { app().ext.options(&w, &app().ext.id_of(c)) }
            ok(h)
        }
        #[unsafe(method(webExtensionController:promptForPermissions:inTab:forExtensionContext:completionHandler:))]
        fn ask_perms(&self, _x: &WKWebExtensionController, p: &NSSet<WKWebExtensionPermission>, _t: Option<&TabP>, c: &WKWebExtensionContext, h: &DynBlock<dyn Fn(NonNull<NSSet<WKWebExtensionPermission>>, *mut NSDate)>) {
            let names: Vec<String> = p.iter().map(|p| p.to_string()).collect();
            let (h, p) = (h.copy(), p.retain());
            grant(c, &format!("It wants to use: {}.", names.join(", ")), names.clone(), vec![], move |yes| {
                let s = if yes { p.clone() } else { NSSet::new() };
                h.call((NonNull::from(&*s), std::ptr::null_mut()))
            });
        }
        #[unsafe(method(webExtensionController:promptForPermissionToAccessURLs:inTab:forExtensionContext:completionHandler:))]
        fn ask_urls(&self, _x: &WKWebExtensionController, p: &NSSet<NSURL>, _t: Option<&TabP>, c: &WKWebExtensionContext, h: &DynBlock<dyn Fn(NonNull<NSSet<NSURL>>, *mut NSDate)>) {
            let names: Vec<String> = p.iter().map(|u| crate::address::host(&url_str(&u)).to_string()).collect();
            let (h, p) = (h.copy(), p.retain());
            grant(c, &format!("It wants to read and change: {}.", names.join(", ")), vec![], vec![], move |yes| {
                let s = if yes { p.clone() } else { NSSet::new() };
                h.call((NonNull::from(&*s), std::ptr::null_mut()))
            });
        }
        #[unsafe(method(webExtensionController:promptForPermissionMatchPatterns:inTab:forExtensionContext:completionHandler:))]
        fn ask_patterns(&self, _x: &WKWebExtensionController, p: &NSSet<WKWebExtensionMatchPattern>, _t: Option<&TabP>, c: &WKWebExtensionContext, h: &DynBlock<dyn Fn(NonNull<NSSet<WKWebExtensionMatchPattern>>, *mut NSDate)>) {
            let names: Vec<String> = p.iter().map(|u| unsafe { u.string() }.to_string()).collect();
            let (h, p) = (h.copy(), p.retain());
            grant(c, &format!("It wants to read and change: {}.", names.join(", ")), vec![], names.clone(), move |yes| {
                let s = if yes { p.clone() } else { NSSet::new() };
                h.call((NonNull::from(&*s), std::ptr::null_mut()))
            });
        }
        #[unsafe(method(webExtensionController:didUpdateAction:forExtensionContext:))]
        fn updated(&self, _x: &WKWebExtensionController, _a: &WKWebExtensionAction, _c: &WKWebExtensionContext) {
            app().wins().iter().for_each(|w| w.side.refresh_exts(w));
        }
        #[unsafe(method(webExtensionController:presentPopupForAction:forExtensionContext:completionHandler:))]
        fn popup(&self, _x: &WKWebExtensionController, a: &WKWebExtensionAction, c: &WKWebExtensionContext, h: &Done) {
            let id = app().ext.id_of(c);
            if let Some(w) = app().front()
                && let Some(p) = unsafe { a.popupPopover() }
            {
                #[cfg(feature = "test-hooks")]
                if let Some(v) = unsafe { a.popupWebView() } {
                    let _: () = unsafe { msg_send![&v, _setWindowOcclusionDetectionEnabled: false] };
                }
                let b = w.side.ext_button(&id);
                match unsafe { b.superview() } {
                    Some(_) => p.showRelativeToRect_ofView_preferredEdge(b.bounds(), &b, NSRectEdge::MaxY),
                    _ => p.showRelativeToRect_ofView_preferredEdge(rect(0.0, 0.0, 1.0, 1.0), &w.area, NSRectEdge::MaxY),
                }
            }
            ok(h)
        }
    }
);

fn grant(c: &WKWebExtensionContext, body: &str, perms: Vec<String>, hosts: Vec<String>, done: impl Fn(bool) + 'static) {
    let Some(w) = app().front() else { return done(false) };
    let id = app().ext.id_of(c);
    let name = unsafe { c.webExtension().displayName() }.map(|n| n.to_string()).unwrap_or_default();
    ask(&w.ns, &format!("Allow {name}?"), body, &["Allow", "Don't Allow"], None, move |i, _| {
        if i == 0 {
            app().ext.remember(&id, perms.clone(), hosts.clone());
        }
        done(i == 0)
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn warns_about_limits() {
        let read = |s: &str| {
            let d = NSData::with_bytes(s.as_bytes());
            let v = NSJSONSerialization::JSONObjectWithData_options_error(&d, NSJSONReadingOptions(0)).unwrap();
            let v: Retained<NSDictionary<NSString, AnyObject>> = unsafe { Retained::cast_unchecked(v) };
            limits(&v)
        };
        let has = |s: &str, broken: bool, words: &str| {
            let (b, v) = read(s);
            assert!(b == broken && if words.is_empty() { v.is_empty() } else { v.join(" ").contains(words) }, "{s}: {b} {v:?}");
        };
        has(r#"{"permissions":["storage","webRequestBlocking"]}"#, false, "not be able to block");
        has(r#"{"browser_specific_settings":{"gecko":{}}}"#, false, "Firefox");
        has(r#"{"permissions":["declarativeNetRequest"],"browser_specific_settings":{"gecko":{}}}"#, false, "");
        has(r#"{"permissions":["storage"]}"#, false, "");
        has(r#"{"permissions":7,"applications":[],"action":3}"#, false, "");
        has(r#"{"permissions":["debugger","tabGroups"]}"#, true, "developer tools, tab groups");
        has(r#"{"permissions":["bookmarks"]}"#, false, "Parts of this extension");
        has(r#"{"permissions":["sidePanel"]}"#, true, "side panel");
        has(r#"{"permissions":["sidePanel"],"action":{"default_popup":"p.html"}}"#, false, "Parts of this extension");
        has(r#"{"sidebar_action":{}}"#, true, "side panel");
        has(r#"{"permissions":["userScripts"]}"#, true, "your own scripts");
        has(r#"{"permissions":["userScripts","declarativeNetRequest"]}"#, false, "");
    }
    #[test]
    fn adapts() {
        let d = std::env::temp_dir().join(format!("brume-adapt-{}", std::process::id()));
        let make = |manifest: &str| {
            let _ = std::fs::remove_dir_all(&d);
            std::fs::create_dir_all(d.join("in")).unwrap();
            std::fs::write(d.join("in/manifest.json"), manifest).unwrap();
            std::fs::write(d.join("in/bg.js"), "go()").unwrap();
            std::fs::write(d.join("out.js"), "go()").unwrap();
            std::fs::write(d.join("in/p.html"), "<HTML><Head><script src=a.js>").unwrap();
            adapt(&d.join("in")).is_some()
        };
        let bg = || std::fs::read_to_string(d.join("in/bg.js")).unwrap();
        assert!(make("\u{feff}{\"background\":{\"service_worker\":\"/bg.js\",\"type\":\"module\"}}"));
        assert_eq!(std::fs::read_to_string(d.join("in/p.html")).unwrap(), "<HTML><Head><script src=\"/brume-compat.js\"></script><script src=a.js>");
        assert_eq!(bg(), "import \"/brume-compat.js\";\ngo()");
        assert!(make(r#"{"background":{"scripts":["bg.js"]}}"#));
        assert!(bg().starts_with(COMPAT) && bg().ends_with("go()"));
        assert!(!make(r#"{"background":{"service_worker":"../out.js"}}"#));
        assert_eq!(std::fs::read_to_string(d.join("out.js")).unwrap(), "go()");
        assert!(!make("{}"));
        std::fs::remove_dir_all(&d).unwrap();
    }
    #[test]
    fn crx() {
        let zip = b"PK\x03\x04rest";
        assert_eq!(unwrap_crx(zip), Some(&zip[..]));
        let mut v3 = b"Cr24\x03\0\0\0\x02\0\0\0hh".to_vec();
        v3.extend(zip);
        assert_eq!(unwrap_crx(&v3), Some(&zip[..]));
        let mut v2 = b"Cr24\x02\0\0\0\x01\0\0\0\x02\0\0\0kss".to_vec();
        v2.extend(zip);
        assert_eq!(unwrap_crx(&v2), Some(&zip[..]));
        for bad in [&b"Cr24"[..], b"Cr24\x03\0\0\0\xff\xff\xff\xff", b"hello", b""] {
            assert_eq!(unwrap_crx(bad), None);
        }
    }
}
