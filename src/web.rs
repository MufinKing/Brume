//! Creating web views and answering their questions (links, popups, downloads, errors, dialogs).
use crate::app::{Download, app};
use crate::model::{Id, Section};
use crate::util::*;
use crate::views::Pan;
use crate::win::Win;
use crate::{address, pages};
use block2::{DynBlock, RcBlock};
use objc2::rc::Retained;
use objc2::runtime::{AnyClass, AnyObject, Bool, NSObject, NSObjectProtocol, ProtocolObject};
use objc2::{AnyThread, ClassType, DefinedClass, MainThreadOnly, Message, define_class, msg_send};
use objc2_app_kit::*;
use objc2_foundation::*;
use objc2_web_kit::*;
use std::cell::{Cell, RefCell};
use std::ffi::c_void;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Instant;

/// A tab that is awake.
pub struct Live {
    pub web: Retained<WKWebView>,
    pub pane: Retained<Pan>,
    pub clip: Retained<Pan>,
    pub bar: Retained<Pan>,
    pub del: Retained<TabDelegate>,
    pub kind: Kind,
    pub audio: Cell<bool>,
    pub seen: Cell<Instant>,
    pub crashed: Cell<Option<Instant>>,
    pub rules_on: Cell<bool>,
    /// Dialogs this page has opened, and whether the user has had enough of them.
    pub dialogs: Cell<u32>,
    /// While an extension is being fetched, so a second press can't add it twice.
    pub adding: Cell<bool>,
    /// The floating "Add to Brume" button, when the store's page has no place for one.
    pub add: RefCell<Option<Retained<Pan>>>,
    pub quiet: Cell<bool>,
    /// Times a passkey request from this page was turned down.
    pub refused: Cell<u32>,
    /// 2 while one of our error pages is on its way, 1 while it shows. Those are not visits.
    pub failed: Cell<u8>,
    /// Text was typed inside an embedded frame, which `BUSY` cannot look into.
    pub framed: Cell<bool>,
    /// The last attempt to put the tab to sleep.
    pub tried: Cell<Option<Instant>>,
    /// The pages kept for a quick "back" were dropped since the tab was last shown.
    pub trimmed: Cell<bool>,
    /// Processor time at the last look, and how many looks in a row found the tab busy out of sight.
    pub spent: Cell<Option<(Instant, f64)>>,
    pub hot: Cell<u8>,
}

/// What to do with a link from the page's menu.
#[derive(Clone, Copy)]
pub enum How {
    Background,
    Glance,
    Split,
}

/// Remembers the fields typed into. Search boxes don't count: nobody mourns a query.
/// Embedded frames report theirs to the app, once per field.
const TYPED: &str = "window.typed=new Set();addEventListener('input',e=>{const t=e.composedPath()[0];
if(/^(search|checkbox|radio|range|color|hidden|submit|button)$/.test(t.type||'')||/search/i.test([t.name,t.id,t.placeholder,t.ariaLabel].join())||t.closest?.('[role=search]')||typed.has(t))return;typed.add(t);if(top!==self)webkit.messageHandlers.typed.postMessage(0)},true)";
/// Tells the app when a sign-in field gets the cursor and where it is, and when it loses it or fills up.
/// Fields for choosing a new password are left out, as there is nothing to fill in yet.
const LOGIN: &str = "{const pw=e=>e.type=='password'&&!/new-password|one-time-code/.test(e.autocomplete),
ok=e=>{if(e?.tagName!='INPUT'||e.readOnly||e.disabled||e.value)return false;const p=[...(e.form?.querySelectorAll('input[type=password]')||[])];
return pw(e)?p.length<2:/^(text|email|tel)$/.test(e.type)&&(/username|webauthn/.test(e.autocomplete)||p.length==1&&pw(p[0]))};
let on=null;const say=m=>webkit.messageHandlers.login.postMessage(m),
show=e=>{on=e;const r=e.getBoundingClientRect();say([r.left,r.bottom,top===self?1:0].join())},hide=()=>{if(on){on=null;say('')}},
deep=()=>{let e=document.activeElement;while(e?.shadowRoot?.activeElement)e=e.shadowRoot.activeElement;return e};
addEventListener('focusin',e=>{const t=e.composedPath()[0];ok(t)?show(t):hide()},true);
addEventListener('focusout',hide,true);addEventListener('pagehide',hide);
addEventListener('focus',e=>{if(e.target===window&&ok(deep()))show(deep())});
addEventListener('input',()=>on&&!ok(on)?hide():0,true);
let due=0;const move=()=>{if(on&&!due)due=requestAnimationFrame(()=>{due=0;on&&show(on)})};
addEventListener('scroll',move,true);addEventListener('resize',move)}";
/// macOS only lets apps with an entitlement from Apple use passkeys, and refuses Brume without a word.
/// WebKit says they work all the same, which leaves sign-in pages at a dead end. Without these names,
/// sites offer another way to sign in. Extensions that bring their own passkeys can still add them.
const NO_PASSKEYS: &str = "for(const n of['PublicKeyCredential','AuthenticatorResponse','AuthenticatorAssertionResponse','AuthenticatorAttestationResponse'])delete window[n]";
/// On the Chrome Web Store, puts Brume's button where "Add to Chrome" is, which only works in Chrome.
const STORE: &str = "if(top===self&&location.host=='chromewebstore.google.com'){let due=0;const put=()=>{due=0;
for(const b of document.querySelectorAll('button[disabled]')){if(!/chrome/i.test(b.textContent)||b.nextSibling?.brume)continue;
const n=b.cloneNode(true);n.brume=true;for(const e of [n,...n.querySelectorAll('*')])for(const a of [...e.attributes])if(!/^(class|type)$/.test(a.name))e.removeAttribute(a.name);
const w=document.createTreeWalker(n,NodeFilter.SHOW_TEXT);let t,first=true;while(t=w.nextNode())if(t.data.trim()){t.data=first?'Add to Brume':'';first=false}
n.addEventListener('click',e=>{if(e.isTrusted)webkit.messageHandlers.store.postMessage('add')});
b.style.setProperty('display','none','important');b.after(n);webkit.messageHandlers.store.postMessage('shown')}};
new MutationObserver(()=>{if(!due)due=setTimeout(put,50)}).observe(document,{childList:true,subtree:true,attributes:true,attributeFilter:['disabled']})}";
/// 'dirty' while the page holds typed text or a video in Picture in Picture.
pub const BUSY: &str = "[...(window.typed||[])].some(e=>e.isConnected&&(e.isContentEditable?e.textContent:e.value??'?').trim())
||[...document.querySelectorAll('input,textarea')].some(e=>!['hidden','search','checkbox','radio','submit','button','range','color'].includes(e.type)&&e.value!==e.defaultValue)
||[...document.querySelectorAll('video')].some(v=>v.webkitPresentationMode=='picture-in-picture')?'dirty':'clean'";

fn add_scripts(u: &WKUserContentController) {
    for js in [TYPED, LOGIN, STORE] {
        unsafe { u.addUserScript(&WKUserScript::initWithSource_injectionTime_forMainFrameOnly_inContentWorld(
            WKUserScript::alloc(mtm()),
            &ns(js),
            WKUserScriptInjectionTime::AtDocumentStart,
            false,
            &WKContentWorld::defaultClientWorld(mtm()),
        )) }
    }
    let mut js = NO_PASSKEYS.to_string();
    if app().settings.borrow().passkeys {
        js += ";";
        js += crate::passkey::PAGE;
    }
    unsafe { u.addUserScript(&WKUserScript::initWithSource_injectionTime_forMainFrameOnly(WKUserScript::alloc(mtm()), &ns(&js), WKUserScriptInjectionTime::AtDocumentStart, false)) };
}
/// Reads three numbers a page script sent.
pub fn field_at(s: &str) -> Option<[f64; 3]> {
    let v: Vec<f64> = s.split(',').filter_map(|n| n.parse().ok()).filter(|n: &f64| n.is_finite()).collect();
    v.try_into().ok()
}
/// Gives a popup scripts and ad rules of its own instead of its opener's.
pub fn own_controller(c: &WKWebViewConfiguration) {
    let u = unsafe { WKUserContentController::new(mtm()) };
    add_scripts(&u);
    unsafe { c.setUserContentController(&u) };
}

#[derive(Clone, PartialEq, Debug)]
pub enum Kind {
    Web,
    Internal,
    Extension,
}
pub fn kind(u: &str) -> Kind {
    match u.split_once(':').map(|x| x.0) {
        Some("brume") => Kind::Internal,
        Some("webkit-extension") => Kind::Extension,
        _ => Kind::Web,
    }
}

const KEYS: [&str; 6] = ["title", "URL", "estimatedProgress", "loading", "canGoBack", "canGoForward"];

/// Apple calls separate pools pointless since they "no longer have any effect". Measured, they do.
#[allow(deprecated)]
pub type Pool = WKProcessPool;

/// WebKit's helper processes, shared by all tabs. A pool per tab, WebKit's default here, costs each
/// tab a spare process and its own hidden pages. Sites still get separate processes and cookies.
#[allow(deprecated)]
pub fn new_pool() -> Retained<Pool> {
    unsafe {
        // Undocumented: keeps a process ready for the next page.
        let c = AnyClass::get(c"_WKProcessPoolConfiguration")
            .filter(|c| c.instance_method(objc2::sel!(setPrewarmsProcessesAutomatically:)).is_some())
            .filter(|_| WKProcessPool::class().class_method(objc2::sel!(_processPoolWithConfiguration:)).is_some());
        if let Some(c) = c {
            let c: Retained<NSObject> = msg_send![c, new];
            let _: () = msg_send![&c, setPrewarmsProcessesAutomatically: true];
            return msg_send![WKProcessPool::class(), _processPoolWithConfiguration: &*c];
        }
        WKProcessPool::new(mtm())
    }
}

/// `None` when the address belongs to an extension that is not loaded.
pub fn config(win: &Win, u: &str, ws: Id) -> Option<Retained<WKWebViewConfiguration>> {
    unsafe {
        let c = match kind(u) {
            Kind::Extension => return app().ext.context_for(u)?.webViewConfiguration(),
            Kind::Internal => {
                let c = WKWebViewConfiguration::new(mtm());
                pages::attach(&c);
                // Internal pages keep nothing and share nothing with sites.
                c.setWebsiteDataStore(&WKWebsiteDataStore::nonPersistentDataStore(mtm()));
                return Some(c);
            }
            Kind::Web => WKWebViewConfiguration::new(mtm()),
        };
        #[allow(deprecated)]
        c.setProcessPool(&win.pool());
        c.setWebsiteDataStore(&win.data_store(ws));
        c.setWebExtensionController(Some(&app().ext.controller));
        // Sites sniff this to tell Safari from an unknown embedded view.
        c.setApplicationNameForUserAgent(Some(&ns(&app().ua_suffix)));
        add_scripts(&c.userContentController());
        // Sites may autoplay silently; sound needs a click.
        c.setMediaTypesRequiringUserActionForPlayback(WKAudiovisualMediaTypes::Audio);
        let p = c.preferences();
        p.setElementFullscreenEnabled(true);
        // "Inspect" in the right-click menu.
        if p.respondsToSelector(objc2::sel!(_setDeveloperExtrasEnabled:)) {
            let _: () = msg_send![&p, _setDeveloperExtrasEnabled: true];
        }
        p.setFraudulentWebsiteWarningEnabled(true);
        p.setJavaScriptCanOpenWindowsAutomatically(false);
        p.setInactiveSchedulingPolicy(WKInactiveSchedulingPolicy::Throttle);
        // Newer or undocumented switches, used only where this macOS has them.
        // The longer a page stays hidden, the rarer its timers. Pages playing sound are exempt.
        if p.respondsToSelector(objc2::sel!(_setHiddenPageDOMTimerThrottlingAutoIncreases:)) {
            let _: () = msg_send![&p, _setHiddenPageDOMTimerThrottlingAutoIncreases: true];
        }
        if p.respondsToSelector(objc2::sel!(_setAllowsPictureInPictureMediaPlayback:)) {
            let _: () = msg_send![&p, _setAllowsPictureInPictureMediaPlayback: true];
        }
        if app().settings.borrow().no_track {
            if p.respondsToSelector(objc2::sel!(_setDNSPrefetchingEnabled:)) {
                let _: () = msg_send![&p, _setDNSPrefetchingEnabled: false];
            }
            let d = c.defaultWebpagePreferences();
            if d.respondsToSelector(objc2::sel!(setGlobalPrivacyControlEnabled:)) {
                let _: () = msg_send![&d, setGlobalPrivacyControlEnabled: true];
            }
        }
        Some(c)
    }
}

pub fn make(win: &Win, id: Id, k: Kind, c: &WKWebViewConfiguration) -> Rc<Live> {
    unsafe {
        let web = PageView::alloc(mtm()).set_ivars(win.id);
        let web: Retained<PageView> = msg_send![super(web), initWithFrame: rect(0.0, 0.0, 800.0, 600.0), configuration: c];
        let web: Retained<WKWebView> = web.into_super();
        #[cfg(feature = "test-hooks")]
        let _: () = msg_send![&web, _setWindowOcclusionDetectionEnabled: false];
        let del = TabDelegate::new(win.id, id);
        web.setNavigationDelegate(Some(ProtocolObject::from_ref(&*del)));
        web.setUIDelegate(Some(ProtocolObject::from_ref(&*del)));
        if k == Kind::Web {
            for n in ["typed", "login", "store"] {
                c.userContentController().addScriptMessageHandler_contentWorld_name(ProtocolObject::from_ref(&*del), &WKContentWorld::defaultClientWorld(mtm()), &ns(n));
            }
            if app().settings.borrow().passkeys {
                c.userContentController().addScriptMessageHandlerWithReply_contentWorld_name(ProtocolObject::from_ref(&*del), &WKContentWorld::pageWorld(mtm()), &ns("passkey"));
            }
        }
        web.setAllowsBackForwardNavigationGestures(true);
        web.setAllowsMagnification(true);
        web.setInspectable(k != Kind::Internal);
        for key in KEYS {
            web.addObserver_forKeyPath_options_context(&del, &ns(key), NSKeyValueObservingOptions::New, std::ptr::null_mut());
        }
        let pane = Pan::new(rect(0.0, 0.0, 800.0, 600.0));
        let clip = Pan::new(pane.bounds());
        let l = layer(&clip);
        l.setMasksToBounds(true);
        clip.addSubview(&web);
        let bar = Pan::new(rect(0.0, 0.0, 0.0, 2.5));
        clip.addSubview(&bar);
        pane.addSubview(&clip);
        Rc::new(Live { web, pane, clip, bar, del, kind: k, audio: Cell::new(false), seen: Cell::new(Instant::now()), crashed: Cell::new(None), rules_on: Cell::new(false), dialogs: Cell::new(0), add: RefCell::new(None), adding: Cell::new(false), quiet: Cell::new(false), refused: Cell::new(0), failed: Cell::new(0), framed: Cell::new(false), tried: Cell::new(None), trimmed: Cell::new(false), spent: Cell::new(None), hot: Cell::new(0) })
    }
}

impl Live {
    pub fn load(&self, u: &str) {
        let Some(n) = url(u) else { return };
        unsafe {
            if u.starts_with("file:") {
                let dir = n.URLByDeletingLastPathComponent().unwrap_or(n.clone());
                self.web.loadFileURL_allowingReadAccessToURL(&n, &dir);
            } else {
                self.sync_rules(u);
                self.web.loadRequest(&NSURLRequest::requestWithURL(&n));
            }
        }
    }
    /// Turns ad blocking on or off for the site about to load.
    pub fn sync_rules(&self, u: &str) {
        if self.kind != Kind::Web {
            return;
        }
        let rules = app().rules.borrow().clone();
        let want = rules.is_some() && app().blocks_ads(u);
        if self.rules_on.replace(want) != want {
            unsafe {
                let c = self.web.configuration().userContentController();
                match rules {
                    Some(r) if want => c.addContentRuleList(&r),
                    _ => c.removeAllContentRuleLists(),
                }
            }
        }
    }
    /// Must be called once before the view is dropped.
    pub fn detach(&self) {
        crate::passkey::gone(self.del.ivars().tab);
        unsafe {
            for key in KEYS {
                self.web.removeObserver_forKeyPath(&self.del, &ns(key));
            }
            self.web.setNavigationDelegate(None);
            self.web.setUIDelegate(None);
            self.web.stopLoading();
        }
        self.pane.removeFromSuperview();
        self.web.removeFromSuperview();
    }
}

fn escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

fn error_page(title: &str, why: &str) -> String {
    format!(
        "<!doctype html><meta charset=utf-8><meta name=color-scheme content='light dark'><title>{h}</title>
<style>body{{font:15px -apple-system;display:grid;place-content:center;height:90vh;margin:0;text-align:center;max-width:28rem;margin:auto}}h1{{font-size:22px;font-weight:600}}p{{opacity:.7;line-height:1.5}}button{{font:inherit;padding:.5rem 1.1rem;border-radius:9px;border:0;background:#8883;cursor:pointer}}</style>
<h1>{h}</h1><p>{w}</p><p><button onclick='location.reload()'>Try again</button></p>",
        h = escape(title),
        w = escape(why)
    )
}

pub fn show_error(l: &Live, u: &str, title: &str, why: &str) {
    if let Some(n) = url(u) {
        l.failed.set(2);
        unsafe { l.web.loadSimulatedRequest_responseHTMLString(&NSURLRequest::requestWithURL(&n), &ns(&error_page(title, why))) };
    }
}

define_class!(
    /// A page. Only its right-click menu differs from WebKit's.
    #[unsafe(super(WKWebView))]
    #[thread_kind = MainThreadOnly]
    #[name = "BrumePageView"]
    #[ivars = u64]
    pub struct PageView;
    unsafe impl NSObjectProtocol for PageView {}
    impl PageView {
        #[unsafe(method(willOpenMenu:withEvent:))]
        fn menu(&self, m: &NSMenu, e: &NSEvent) {
            let _: () = unsafe { msg_send![super(self), willOpenMenu: m, withEvent: e] };
            page_menu(*self.ivars(), m);
            whole_page(*self.ivars(), self, m);
            tidy(m)
        }
    }
);

/// Brume has tabs where WebKit's menu speaks of windows, and more ways to open a link.
fn page_menu(win: u64, m: &NSMenu) {
    for i in m.itemArray().iter() {
        let id = i.identifier().map(|s| s.to_string()).unwrap_or_default();
        match id.as_str() {
            "WKMenuItemIdentifierInspectElement" => i.setTitle(&ns("Inspect")),
            "WKMenuItemIdentifierOpenImageInNewWindow" => i.setTitle(&ns("Open Image in New Tab")),
            "WKMenuItemIdentifierOpenMediaInNewWindow" => i.setTitle(&ns("Open Media in New Tab")),
            "WKMenuItemIdentifierOpenFrameInNewWindow" => i.setTitle(&ns("Open Frame in New Tab")),
            "WKMenuItemIdentifierOpenLinkInNewWindow" => {
                i.setTitle(&ns("Open Link in New Tab"));
                let mut at = m.indexOfItem(&i);
                for (t, how) in [("Open Link in Background", How::Background), ("Preview Link", How::Glance), ("Open Link in Split View", How::Split)] {
                    at += 1;
                    let i = i.clone();
                    // WebKit does not say which link was clicked. Its own item does, by asking for a new window.
                    m.insertItem_atIndex(&plain(t, move || {
                        let Some(w) = app().win(win) else { return };
                        w.next_link.set(Some((how, Instant::now())));
                        unsafe { NSApplication::sharedApplication(mtm()).sendAction_to_from(i.action().unwrap(), i.target().as_deref(), Some(&i)) };
                    }), at);
                }
            }
            _ => {}
        }
    }
}

/// What a right-click offers is up to WebKit's names for its items: these belong to a link, a picture, a video or a text field.
fn is_page(ids: &[String]) -> bool {
    !ids.iter().any(|i| ["OpenLink", "Image", "Media", "Paste"].iter().any(|k| i.contains(k)))
}

/// Adds what can be done with the whole page. WebKit offers Reload on empty space only, and nothing on plain text.
fn whole_page(win: u64, web: &WKWebView, m: &NSMenu) {
    let ids: Vec<_> = m.itemArray().iter().map(|i| i.identifier().map(|s| s.to_string()).unwrap_or_default()).collect();
    let Some(w) = app().win(win) else { return };
    let Some((id, l)) = w.lives().into_iter().find(|(_, l)| std::ptr::eq(&*l.web, web)) else { return };
    if !is_page(&ids) || l.kind != Kind::Web {
        return;
    }
    for (i, n) in m.itemArray().iter().zip(&ids) {
        if ["GoBack", "GoForward", "Reload", "Stop"].iter().any(|k| *n == format!("WKMenuItemIdentifier{k}")) {
            m.removeItem(&i);
        }
    }
    let at = Cell::new(m.itemArray().iter().position(|i| i.identifier().is_some_and(|s| s.to_string().ends_with("InspectElement"))).map_or(m.numberOfItems(), |i| i as isize));
    let put = |i: &NSMenuItem| {
        m.insertItem_atIndex(i, at.get());
        at.set(at.get() + 1);
    };
    let line = || if at.get() > 0 && m.itemAtIndex(at.get() - 1).is_some_and(|i| !i.isSeparatorItem()) { put(&NSMenuItem::separatorItem(mtm())) };
    // The page may be gone by the time an item is chosen.
    let add = |t: &str, on: bool, f: fn(&Rc<Win>, Id, &Rc<Live>)| {
        let i = plain(t, move || if let Some((w, l)) = app().win(win).and_then(|w| w.live(id).map(|l| (w, l))) { f(&w, id, &l) });
        i.setEnabled(on);
        put(&i)
    };
    let u = l.url().unwrap_or_default();
    let real = u.starts_with("http");
    line();
    add("Back", unsafe { web.canGoBack() }, |_, _, l| { unsafe { l.web.goBack() }; });
    add("Forward", unsafe { web.canGoForward() }, |_, _, l| { unsafe { l.web.goForward() }; });
    if unsafe { web.isLoading() } {
        add("Stop", true, |_, _, l| unsafe { l.web.stopLoading() });
    } else {
        add("Reload", true, |_, _, l| { unsafe { l.web.reload() }; });
    }
    line();
    add(if app().store.is_bookmarked(&u) { "Remove Bookmark" } else { "Bookmark Page" }, real, |w, id, _| w.bookmark(id));
    add("Save Page As…", true, |w, _, l| save_page(w, l));
    add("Select All", true, |_, _, l| { unsafe { NSApplication::sharedApplication(mtm()).sendAction_to_from(objc2::sel!(selectAll:), Some(&l.web), None) }; });
    line();
    add("Take Screenshot", true, |w, _, l| screenshot(w, l));
    add("Share Page…", real, share);
    line();
    add("View Page Source", true, |w, id, l| view_source(w, id, l));
}

/// Drops lines with nothing between them, and those at either end.
fn tidy(m: &NSMenu) {
    let mut last: Option<Retained<NSMenuItem>> = None;
    let mut any = false;
    for i in m.itemArray().iter().filter(|i| !i.isHidden()) {
        if !i.isSeparatorItem() {
            (last, any) = (None, true);
        } else if last.is_some() || !any {
            m.removeItem(&i);
        } else {
            last = Some(i);
        }
    }
    if let Some(i) = last {
        m.removeItem(&i);
    }
}

/// A file name made from the page's title.
fn file_name(l: &Live, ext: &str) -> String {
    let t = unsafe { l.web.title() }.map(|t| t.to_string()).unwrap_or_default();
    let t: String = t.chars().map(|c| if c == '/' || c == ':' || c.is_control() { '-' } else { c }).take(80).collect();
    let t = t.trim().trim_start_matches('.');
    format!("{}.{ext}", if t.is_empty() { "Page" } else { t })
}

/// Saves the page with its pictures as one file, which Safari opens.
fn save_page(w: &Rc<Win>, l: &Live) {
    let (win, name) = (w.id, file_name(l, "webarchive"));
    let b = RcBlock::new(move |d: *mut NSData, _e: *mut NSError| {
        let Some(w) = app().win(win) else { return };
        let Some(d) = (unsafe { Retained::retain(d) }) else { return w.toast("This page could not be saved") };
        let p = NSSavePanel::savePanel(mtm());
        p.setNameFieldStringValue(&ns(&name));
        let q = p.clone();
        let done = RcBlock::new(move |r: NSModalResponse| {
            if r == NSModalResponseOK && let Some(u) = q.URL() && let Some(w) = app().win(win) {
                w.toast(if d.writeToURL_atomically(&u, true) { "Page saved" } else { "The page could not be saved there" });
            }
        });
        p.beginSheetModalForWindow_completionHandler(&w.ns, &done);
    });
    unsafe { l.web.createWebArchiveDataWithCompletionHandler(&b) };
}

/// Pictures the part of the page in view.
// ponytail: the visible part only; WebKit's snapshots stop at the edge of the view. A PDF export has the whole page.
fn screenshot(w: &Rc<Win>, l: &Live) {
    let (win, name) = (w.id, file_name(l, "png"));
    let b = RcBlock::new(move |i: *mut NSImage, _e: *mut NSError| {
        let Some(w) = app().win(win) else { return };
        let png = unsafe { i.as_ref() }
            .and_then(|i| i.TIFFRepresentation())
            .and_then(|t| NSBitmapImageRep::imageRepWithData(&t))
            .and_then(|r| unsafe { r.representationUsingType_properties(NSBitmapImageFileType::PNG, &NSDictionary::new()) });
        let Some(png) = png else { return w.toast("The screenshot failed") };
        let p = NSPasteboard::generalPasteboard();
        p.clearContents();
        p.setData_forType(Some(&png), unsafe { NSPasteboardTypePNG });
        let saved = std::fs::write(free_path(&format!("Screenshot {name}")), png.to_vec()).is_ok();
        w.toast(if saved { "Screenshot copied and saved in Downloads" } else { "Screenshot copied" });
    });
    unsafe { l.web.takeSnapshotWithConfiguration_completionHandler(None, &b) };
}

/// AirDrop, Messages and the rest, next to the pointer.
fn share(w: &Rc<Win>, _: Id, l: &Rc<Live>) {
    thread_local!(static PICKER: RefCell<Option<Retained<NSSharingServicePicker>>> = const { RefCell::new(None) });
    let Some(u) = l.url().and_then(|u| url(&u)) else { return };
    let p = unsafe { NSSharingServicePicker::initWithItems(NSSharingServicePicker::alloc(), &NSArray::from_slice(&[&**u as &AnyObject])) };
    let at = l.web.convertPoint_fromView(w.ns.mouseLocationOutsideOfEventStream(), None);
    let b = l.web.bounds().size;
    p.showRelativeToRect_ofView_preferredEdge(rect(at.x.clamp(0.0, b.width - 1.0), at.y.clamp(0.0, b.height - 1.0), 1.0, 1.0), &l.web, NSRectEdge::MinY);
    // Nothing else keeps it while it is open.
    PICKER.set(Some(p));
}

/// Shows what the site sent, or the page as it is now where WebKit no longer has that.
fn view_source(w: &Rc<Win>, id: Id, l: &Rc<Live>) {
    let win = w.id;
    let from = l.url().unwrap_or_default();
    let show = Rc::new(move |s: &str| {
        let Some(w) = app().win(win) else { return };
        let new = w.open("about:blank", Some(id), true);
        let Some(l) = w.live(new) else { return };
        unsafe { l.web.loadHTMLString_baseURL(&ns(&source_page(&from, s)), None) };
    });
    let now = { let l = l.clone(); move |show: Rc<dyn Fn(&str)>| l.eval("document.documentElement.outerHTML", move |s| show(&s.unwrap_or_default())) };
    if !l.web.respondsToSelector(objc2::sel!(_getMainResourceDataWithCompletionHandler:)) {
        return now(show);
    }
    let b = RcBlock::new(move |d: *mut NSData, _e: *mut NSError| {
        let sent = unsafe { d.as_ref() }.map(|d| d.to_vec()).filter(|d| !d.is_empty()).and_then(|d| String::from_utf8(d).ok());
        match sent {
            Some(s) => show(&s),
            None => now(show.clone()),
        }
    });
    let _: () = unsafe { msg_send![&l.web, _getMainResourceDataWithCompletionHandler: &*b] };
}
/// The source is only ever text here: escaped, and with scripts and loading forbidden besides.
fn source_page(from: &str, s: &str) -> String {
    format!(
        "<!doctype html><meta charset=utf-8><meta http-equiv=Content-Security-Policy content=\"default-src 'none';style-src 'unsafe-inline'\"><meta name=color-scheme content='light dark'><title>Source of {}</title><style>pre{{font:12px/1.5 ui-monospace,monospace;white-space:pre-wrap;overflow-wrap:anywhere;margin:16px}}</style><pre>\n{}</pre>",
        escape(address::host(from)),
        escape(s)
    )
}

#[derive(Clone, Copy)]
pub struct DelIvars {
    win: u64,
    tab: Id,
}
impl DelIvars {
    fn win(&self) -> Option<Rc<Win>> {
        app().win(self.win)
    }
}

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "BrumeTabDelegate"]
    #[ivars = DelIvars]
    pub struct TabDelegate;

    unsafe impl NSObjectProtocol for TabDelegate {}
    unsafe impl WKScriptMessageHandler for TabDelegate {
        #[unsafe(method(userContentController:didReceiveScriptMessage:))]
        fn told(&self, _c: &WKUserContentController, m: &WKScriptMessage) {
            let Some(w) = self.ivars().win() else { return };
            let tab = self.ivars().tab;
            let name = unsafe { m.name() }.to_string();
            if name == "store" {
                match unsafe { m.body() }.downcast::<NSString>().map(|s| s.to_string()).as_deref() {
                    Ok("add") => w.add_from_store(tab),
                    _ => if let Some(b) = w.live(tab).and_then(|l| l.add.take()) { b.removeFromSuperview() },
                }
            } else if name == "login" {
                let at = unsafe { m.body() }.downcast::<NSString>().ok().and_then(|s| field_at(&s.to_string()));
                w.offer_password(tab, at)
            } else if let Some(l) = w.live(tab) { l.framed.set(true) }
        }
    }
    unsafe impl WKScriptMessageHandlerWithReply for TabDelegate {
        #[unsafe(method(userContentController:didReceiveScriptMessage:replyHandler:))]
        fn asked(&self, _c: &WKUserContentController, m: &WKScriptMessage, r: &DynBlock<dyn Fn(*mut AnyObject, *mut NSString)>) {
            let r = r.copy();
            match self.ivars().win() {
                Some(w) => crate::passkey::told(&w, self.ivars().tab, m, r),
                None => r.call((std::ptr::null_mut(), &raw const *ns("closed") as *mut NSString)),
            }
        }
    }

    impl TabDelegate {
        #[unsafe(method(observeValueForKeyPath:ofObject:change:context:))]
        fn observe(&self, key: Option<&NSString>, _o: Option<&AnyObject>, _c: Option<&AnyObject>, _x: *mut c_void) {
            if let (Some(w), Some(k)) = (self.ivars().win(), key) {
                w.web_changed(self.ivars().tab, &k.to_string());
            }
        }
        /// "Download Linked File" and "Download Image" in the page's menu. Not in Apple's documentation;
        /// without it those two do nothing.
        #[unsafe(method(_webView:contextMenuDidCreateDownload:))]
        fn menu_dl(&self, _w: &WKWebView, d: &WKDownload) {
            unsafe { d.setDelegate(Some(ProtocolObject::from_ref(self))) }
        }
    }

    unsafe impl WKNavigationDelegate for TabDelegate {
        #[unsafe(method(webView:decidePolicyForNavigationAction:preferences:decisionHandler:))]
        fn decide(&self, web: &WKWebView, a: &WKNavigationAction, p: &WKWebpagePreferences, h: &DynBlock<dyn Fn(WKNavigationActionPolicy, *const WKWebpagePreferences)>) {
            app().ext.allow_rules(p);
            h.call((self.policy(web, a), p));
        }

        #[unsafe(method(webView:decidePolicyForNavigationResponse:decisionHandler:))]
        fn decide_response(&self, _w: &WKWebView, r: &WKNavigationResponse, h: &DynBlock<dyn Fn(WKNavigationResponsePolicy)>) {
            let attach = unsafe { r.response() }
                .downcast_ref::<NSHTTPURLResponse>()
                .and_then(|r| r.valueForHTTPHeaderField(&ns("Content-Disposition")))
                .is_some_and(|v| v.to_string().trim_start().to_lowercase().starts_with("attachment"));
            let dl = attach || !unsafe { r.canShowMIMEType() };
            h.call((if dl { WKNavigationResponsePolicy::Download } else { WKNavigationResponsePolicy::Allow },));
        }

        #[unsafe(method(webView:navigationAction:didBecomeDownload:))]
        fn action_dl(&self, _w: &WKWebView, _a: &WKNavigationAction, d: &WKDownload) {
            unsafe { d.setDelegate(Some(ProtocolObject::from_ref(self))) }
        }
        #[unsafe(method(webView:navigationResponse:didBecomeDownload:))]
        fn response_dl(&self, _w: &WKWebView, _r: &WKNavigationResponse, d: &WKDownload) {
            unsafe { d.setDelegate(Some(ProtocolObject::from_ref(self))) }
        }

        #[unsafe(method(webView:didCommitNavigation:))]
        fn committed(&self, _w: &WKWebView, _n: Option<&WKNavigation>) {
            if let Some(w) = self.ivars().win() { w.committed(self.ivars().tab) }
        }
        #[unsafe(method(webView:didFinishNavigation:))]
        fn finished(&self, _w: &WKWebView, _n: Option<&WKNavigation>) {
            if let Some(w) = self.ivars().win() { w.page_loaded(self.ivars().tab) }
        }

        #[unsafe(method(webView:didFailProvisionalNavigation:withError:))]
        fn failed(&self, _w: &WKWebView, _n: Option<&WKNavigation>, e: &NSError) {
            let domain = e.domain().to_string();
            // Cancelled loads and loads that turned into downloads are not failures.
            if e.code() == -999 || domain == "WebKitErrorDomain" {
                // The old page is still there, so its address comes back.
                if let Some(w) = self.ivars().win() { w.web_changed(self.ivars().tab, "URL") }
                return;
            }
            let bad = e.userInfo().objectForKey(&ns("NSErrorFailingURLStringKey")).and_then(|o| o.downcast::<NSString>().ok()).map(|s| s.to_string());
            let Some(bad) = bad.or_else(|| self.ivars().win()?.tab_url(self.ivars().tab)) else { return };
            let Some(l) = self.ivars().win().and_then(|w| w.live(self.ivars().tab)) else { return };
            show_error(&l, &bad, &format!("Can't open {}", address::host(&bad)), &e.localizedDescription().to_string());
        }

        #[unsafe(method(webViewWebContentProcessDidTerminate:))]
        fn died(&self, _w: &WKWebView) {
            if let Some(w) = self.ivars().win() { w.crashed(self.ivars().tab) }
        }

        #[unsafe(method(webView:didReceiveAuthenticationChallenge:completionHandler:))]
        fn auth(&self, _w: &WKWebView, c: &NSURLAuthenticationChallenge, h: &DynBlock<dyn Fn(NSURLSessionAuthChallengeDisposition, *mut NSURLCredential)>) {
            let space = c.protectionSpace();
            let method = space.authenticationMethod().to_string();
            let basic = method == "NSURLAuthenticationMethodHTTPBasic" || method == "NSURLAuthenticationMethodHTTPDigest" || method == "NSURLAuthenticationMethodDefault";
            let win = self.ivars().win().filter(|_| basic && c.previousFailureCount() < 3);
            let Some(win) = win else {
                return h.call((NSURLSessionAuthChallengeDisposition::PerformDefaultHandling, std::ptr::null_mut()));
            };
            sign_in(&win.ns, &space.host().to_string(), h.copy());
        }
    }

    unsafe impl WKUIDelegate for TabDelegate {
        #[unsafe(method_id(webView:createWebViewWithConfiguration:forNavigationAction:windowFeatures:))]
        fn popup(&self, _w: &WKWebView, c: &WKWebViewConfiguration, a: &WKNavigationAction, _f: &WKWindowFeatures) -> Option<Retained<WKWebView>> {
            let u = unsafe { a.request() }.URL().map(|u| url_str(&u)).unwrap_or_default();
            self.new_page(&u, c)
        }
        #[unsafe(method(webViewDidClose:))]
        fn closed(&self, _w: &WKWebView) {
            if let Some(w) = self.ivars().win() { w.close_tab(self.ivars().tab, true) }
        }
        #[unsafe(method(webView:runJavaScriptAlertPanelWithMessage:initiatedByFrame:completionHandler:))]
        fn alert(&self, _w: &WKWebView, m: &NSString, f: &WKFrameInfo, h: &DynBlock<dyn Fn()>) {
            let h = h.copy();
            self.dialog(f, m, &["OK"], None, move |_| h.call(()))
        }
        #[unsafe(method(webView:runJavaScriptConfirmPanelWithMessage:initiatedByFrame:completionHandler:))]
        fn confirm(&self, _w: &WKWebView, m: &NSString, f: &WKFrameInfo, h: &DynBlock<dyn Fn(Bool)>) {
            let h = h.copy();
            self.dialog(f, m, &["OK", "Cancel"], None, move |t| h.call((Bool::new(t.is_some()),)))
        }
        #[unsafe(method(webView:runJavaScriptTextInputPanelWithPrompt:defaultText:initiatedByFrame:completionHandler:))]
        fn prompt(&self, _w: &WKWebView, m: &NSString, d: Option<&NSString>, f: &WKFrameInfo, h: &DynBlock<dyn Fn(*mut NSString)>) {
            let h = h.copy();
            let d = d.map(|d| d.to_string()).unwrap_or_default();
            self.dialog(f, m, &["OK", "Cancel"], Some(&d), move |t| {
                let t = t.map(|t| ns(&t));
                h.call((t.as_ref().map_or(std::ptr::null_mut(), |t| Retained::as_ptr(t) as *mut _),))
            })
        }
        #[unsafe(method(webView:runOpenPanelWithParameters:initiatedByFrame:completionHandler:))]
        fn open_panel(&self, _w: &WKWebView, p: &WKOpenPanelParameters, _f: &WKFrameInfo, h: &DynBlock<dyn Fn(*mut NSArray<NSURL>)>) {
            let Some(w) = self.ivars().win() else { return h.call((std::ptr::null_mut(),)) };
            let panel = NSOpenPanel::openPanel(mtm());
            unsafe {
                panel.setAllowsMultipleSelection(p.allowsMultipleSelection());
                panel.setCanChooseDirectories(p.allowsDirectories());
            }
            panel.setCanChooseFiles(true);
            let (h, q) = (h.copy(), panel.clone());
            let b = block2::RcBlock::new(move |r: NSModalResponse| {
                if r == NSModalResponseOK {
                    h.call((Retained::as_ptr(&q.URLs()) as *mut _,))
                } else {
                    h.call((std::ptr::null_mut(),))
                }
            });
            panel.beginSheetModalForWindow_completionHandler(&w.ns, &b);
        }
    }

    unsafe impl WKDownloadDelegate for TabDelegate {
        #[unsafe(method(download:decideDestinationUsingResponse:suggestedFilename:completionHandler:))]
        fn destination(&self, d: &WKDownload, _r: &NSURLResponse, name: &NSString, h: &DynBlock<dyn Fn(*mut NSURL)>) {
            let path = free_path(&name.to_string());
            let u = NSURL::fileURLWithPath(&ns(&path.to_string_lossy()));
            app().download_started(Download { n: 0, id: d as *const _ as usize, path, state: "running", task: Some(d.retain()), _keep: self.retain(), url: unsafe { d.originalRequest() }.and_then(|r| r.URL()).map(|u| url_str(&u)).unwrap_or_default() });
            h.call((Retained::as_ptr(&u) as *mut _,));
            // A tab opened only for this file has nothing to show.
            let DelIvars { win, tab } = *self.ivars();
            later(0.2, move || {
                let Some(w) = app().win(win) else { return };
                if w.live(tab).is_some_and(|l| unsafe { l.web.backForwardList().currentItem() }.is_none() && !unsafe { l.web.isLoading() }) {
                    w.close_tab(tab, true);
                }
            });
        }
        #[unsafe(method(downloadDidFinish:))]
        fn done(&self, d: &WKDownload) { app().download_ended(d as *const _ as usize, "done") }
        #[unsafe(method(download:didFailWithError:resumeData:))]
        fn dl_failed(&self, d: &WKDownload, _e: &NSError, _r: Option<&NSData>) { app().download_ended(d as *const _ as usize, "failed") }
    }
);

fn origin(f: &WKFrameInfo) -> String {
    let h = unsafe { f.securityOrigin().host() }.to_string();
    if h.is_empty() { "This page says".into() } else { format!("{h} says") }
}

/// A name in Downloads that does not exist yet. The site's name is reduced to its last component.
fn free_path(name: &str) -> PathBuf {
    let dir = std::env::var_os("BRUME_DOWNLOADS").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join("Downloads"));
    let _ = std::fs::create_dir_all(&dir);
    let name = name.rsplit(['/', '\\']).next().unwrap_or("").trim_start_matches('.');
    let name = if name.is_empty() { "download" } else { name };
    let (stem, ext) = match name.rsplit_once('.') {
        Some((s, e)) if !s.is_empty() => (s, format!(".{e}")),
        _ => (name, String::new()),
    };
    (0..).map(|i| dir.join(if i == 0 { name.to_string() } else { format!("{stem} ({i}){ext}") })).find(|p| !p.exists()).unwrap()
}

fn sign_in(w: &NSWindow, host: &str, h: block2::RcBlock<dyn Fn(NSURLSessionAuthChallengeDisposition, *mut NSURLCredential)>) {
    let a = NSAlert::new(mtm());
    a.setMessageText(&ns(&format!("Sign in to {host}")));
    a.addButtonWithTitle(&ns("Sign In"));
    a.addButtonWithTitle(&ns("Cancel"));
    let v = Pan::new(rect(0.0, 0.0, 260.0, 56.0));
    let user = NSTextField::textFieldWithString(&ns(""), mtm());
    user.setPlaceholderString(Some(&ns("Name")));
    user.setFrame(rect(0.0, 0.0, 260.0, 24.0));
    let pass = NSSecureTextField::new(mtm());
    pass.setPlaceholderString(Some(&ns("Password")));
    pass.setFrame(rect(0.0, 32.0, 260.0, 24.0));
    v.addSubview(&user);
    v.addSubview(&pass);
    a.setAccessoryView(Some(&v));
    a.window().setInitialFirstResponder(Some(&user));
    let b = block2::RcBlock::new(move |r: NSModalResponse| {
        if r == NSAlertFirstButtonReturn {
            let c = NSURLCredential::credentialWithUser_password_persistence(&user.stringValue(), &pass.stringValue(), NSURLCredentialPersistence::ForSession);
            h.call((NSURLSessionAuthChallengeDisposition::UseCredential, Retained::as_ptr(&c) as *mut _));
        } else {
            h.call((NSURLSessionAuthChallengeDisposition::CancelAuthenticationChallenge, std::ptr::null_mut()));
        }
    });
    a.beginSheetModalForWindow_completionHandler(w, Some(&b));
}

impl TabDelegate {
    fn new(win: u64, tab: Id) -> Retained<Self> {
        let this = Self::alloc(mtm()).set_ivars(DelIvars { win, tab });
        unsafe { msg_send![super(this), init] }
    }

    /// Shows a page's dialog over that page, never over another tab. `done` gets the text, or None unless OK was pressed.
    fn dialog(&self, f: &WKFrameInfo, body: &NSString, buttons: &[&str], field: Option<&str>, done: impl Fn(Option<String>) + 'static) {
        let DelIvars { win, tab } = *self.ivars();
        let Some(w) = app().win(win) else { return done(None) };
        let Some(l) = w.live(tab).filter(|l| !l.quiet.get()) else { return done(None) };
        if !w.visible().contains(&tab) {
            w.select(tab);
        }
        let n = l.dialogs.replace(l.dialogs.get() + 1);
        let stop = buttons.len();
        let mut b = buttons.to_vec();
        if n > 0 {
            b.push("Block More Dialogs");
        }
        ask(&w.ns, &origin(f), &body.to_string(), &b, field, move |i, t| {
            if i == stop {
                l.quiet.set(true);
            }
            done((i == 0).then_some(t))
        });
    }

    /// A page asked for a window: it becomes a tab, unless the menu asked for something else.
    fn new_page(&self, u: &str, c: &WKWebViewConfiguration) -> Option<Retained<WKWebView>> {
        let (w, tab) = (self.ivars().win()?, self.ivars().tab);
        let Some((how, _)) = w.next_link.take().filter(|n| n.1.elapsed().as_secs() < 2) else { return w.adopt_popup(tab, u, c) };
        if u.starts_with("http://") || u.starts_with("https://") {
            let u = u.to_string();
            later(0.0, move || match how {
                How::Background => { w.open(&u, Some(tab), false); }
                How::Glance => w.glance(&u),
                How::Split => {
                    let new = w.open(&u, Some(tab), false);
                    w.split(tab, new, None)
                }
            });
        }
        None
    }

    fn policy(&self, web: &WKWebView, a: &WKNavigationAction) -> WKNavigationActionPolicy {
        use WKNavigationActionPolicy as P;
        let DelIvars { tab, .. } = *self.ivars();
        let Some(win) = self.ivars().win() else { return P::Cancel };
        let Some(u) = unsafe { a.request() }.URL().map(|u| url_str(&u)) else { return P::Cancel };
        let scheme = u.split(':').next().unwrap_or("").to_lowercase();
        let main = unsafe { a.targetFrame() }.is_none_or(|f| unsafe { f.isMainFrame() });
        let here = win.live(tab).map(|l| l.kind.clone()).unwrap_or(Kind::Web);

        if here == Kind::Internal {
            // Internal pages can talk to the app, so nothing else may ever load in their view.
            if scheme == "brume" { return P::Allow }
            if main && matches!(scheme.as_str(), "http" | "https") { win.open(&u, Some(tab), true); }
            return P::Cancel;
        }
        match scheme.as_str() {
            "http" | "https" | "about" | "blob" | "data" | "file" | "webkit-extension" => {}
            "brume" => return P::Cancel,
            _ => {
                if main { open_elsewhere(&win, &u, &scheme) }
                return P::Cancel;
            }
        }
        if unsafe { a.shouldPerformDownload() } { return P::Download }
        if unsafe { a.navigationType() } == WKNavigationType::LinkActivated {
            let m = unsafe { a.modifierFlags() };
            // Clicks sent to a background window lose Option, so tests ask for it with a file.
            #[cfg(feature = "test-hooks")]
            let m = if std::fs::remove_file(crate::store::dir().join("option")).is_ok() { m | NSEventModifierFlags::Option } else { m };
            let middle = unsafe { a.buttonNumber() } == 4;
            // Only websites open elsewhere: a modifier must not lift a page's data: or file: link into a tab.
            let site = matches!(scheme.as_str(), "http" | "https");
            if site && (m.contains(NSEventModifierFlags::Command) || middle) {
                win.open(&u, Some(tab), m.contains(NSEventModifierFlags::Shift));
                return P::Cancel;
            }
            // An Essential stays on its site; links out of it open over it, as in Zen.
            let leaves = main && win.s.borrow().tab(tab).is_some_and(|t| t.section == Section::Essential && !address::same_site(&t.url, &u));
            if site && (leaves || m.contains(NSEventModifierFlags::Option)) {
                win.glance(&u);
                return P::Cancel;
            }
        }
        if main && unsafe { a.targetFrame() }.is_some()
            && let Some(l) = win.live(tab)
            && *l.web == *web { l.sync_rules(&u) }
        P::Allow
    }
}

/// Links such as mailto: or zoommtg: leave the browser, so the user confirms first.
fn open_elsewhere(win: &Win, u: &str, scheme: &str) {
    let Some(n) = url(u) else { return };
    let Some(target) = NSWorkspace::sharedWorkspace().URLForApplicationToOpenURL(&n) else {
        return win.toast(&format!("No app can open {scheme}: links"));
    };
    let name = target.lastPathComponent().map(|s| s.to_string().replace(".app", "")).unwrap_or_default();
    ask(&win.ns, &format!("Open this link in {name}?"), &u.chars().take(200).collect::<String>(), &["Open", "Cancel"], None, move |i, _| {
        if i == 0 { NSWorkspace::sharedWorkspace().openURL(&n); }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn page_menus() {
        let v = |s: &[&str]| s.iter().map(|s| format!("WKMenuItemIdentifier{s}")).collect::<Vec<_>>();
        assert!(is_page(&v(&["Reload", "InspectElement"])) && is_page(&v(&["LookUp", "Copy", "CopyLinkWithHighlight", "SearchWeb", "ShareMenu"])));
        assert!(!is_page(&v(&["OpenLink"])) && !is_page(&v(&["CopyImage"])) && !is_page(&v(&["DownloadMedia"])) && !is_page(&v(&["Paste"])));
        assert!(!source_page("https://a.com/<b>", "</pre><script>x</script>").contains("<script"));
    }
    #[test]
    fn login_field_position() {
        assert_eq!(field_at("10,20.5,1"), Some([10.0, 20.5, 1.0]));
        for bad in ["", "1,2", "1,2,3,4", "NaN,1,1", "a,b,c"] {
            assert_eq!(field_at(bad), None, "{bad}");
        }
    }
}
