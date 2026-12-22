//! The app's own pages (settings, history, bookmarks, downloads, extensions) and the bridge they use.
use crate::app::app;
use crate::util::*;
use crate::{address, store};
use block2::{DynBlock, RcBlock};
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, NSObject, NSObjectProtocol, ProtocolObject};
use objc2::{AnyThread, MainThreadOnly, define_class, msg_send};
use objc2_app_kit::*;
use objc2_foundation::*;
use objc2_web_kit::*;
use serde_json::{Value, json};

const HTML: &str = include_str!("../assets/pages.html");

/// Gives a view the `brume:` scheme and the bridge. Never call this for a view that shows websites.
pub fn attach(c: &WKWebViewConfiguration) {
    thread_local!(static H: Retained<Pages> = unsafe { msg_send![super(Pages::alloc(mtm()).set_ivars(())), init] });
    H.with(|h| unsafe {
        c.setURLSchemeHandler_forURLScheme(Some(ProtocolObject::from_ref(&**h)), &ns("brume"));
        c.userContentController().addScriptMessageHandlerWithReply_contentWorld_name(ProtocolObject::from_ref(&**h), &WKContentWorld::pageWorld(mtm()), &ns("brume"));
    });
}

type Reply = RcBlock<dyn Fn(*mut AnyObject, *mut NSString)>;
fn send(r: &Reply, v: Value) {
    let s = ns(&v.to_string());
    r.call((Retained::as_ptr(&s) as *mut AnyObject, std::ptr::null_mut()));
}

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "BrumePages"]
    #[ivars = ()]
    pub struct Pages;
    unsafe impl NSObjectProtocol for Pages {}
    unsafe impl WKURLSchemeHandler for Pages {
        #[unsafe(method(webView:startURLSchemeTask:))]
        fn start(&self, _w: &WKWebView, t: &ProtocolObject<dyn WKURLSchemeTask>) {
            unsafe {
                let Some(u) = t.request().URL() else { return };
                let h = NSDictionary::from_slices(
                    &[&*ns("Content-Type"), &*ns("Content-Security-Policy")],
                    &[&*ns("text/html; charset=utf-8"), &*ns("default-src 'none'; style-src 'unsafe-inline'; script-src 'unsafe-inline'; base-uri 'none'; form-action 'none'")],
                );
                let Some(r) = NSHTTPURLResponse::initWithURL_statusCode_HTTPVersion_headerFields(NSHTTPURLResponse::alloc(), &u, 200, Some(&ns("HTTP/1.1")), Some(&h)) else { return };
                t.didReceiveResponse(&r);
                t.didReceiveData(&NSData::with_bytes(HTML.as_bytes()));
                t.didFinish();
            }
        }
        #[unsafe(method(webView:stopURLSchemeTask:))]
        fn stop(&self, _w: &WKWebView, _t: &ProtocolObject<dyn WKURLSchemeTask>) {}
    }
    unsafe impl WKScriptMessageHandlerWithReply for Pages {
        #[unsafe(method(userContentController:didReceiveScriptMessage:replyHandler:))]
        fn message(&self, _c: &WKUserContentController, m: &WKScriptMessage, r: &DynBlock<dyn Fn(*mut AnyObject, *mut NSString)>) {
            let r = r.copy();
            let from = unsafe { m.frameInfo() };
            let ours = unsafe { from.isMainFrame() && from.securityOrigin().protocol().to_string() == "brume" };
            let body = unsafe { m.body() }.downcast::<NSString>().ok().and_then(|s| serde_json::from_str::<Value>(&s.to_string()).ok());
            match body {
                Some(b) if ours => handle(&b, r),
                _ => send(&r, json!({"error": "refused"})),
            }
        }
    }
);

fn state() -> Value {
    let s = app().settings.borrow();
    let (mut awake, mut total) = (0, 0);
    for w in app().wins() {
        awake += w.lives().len();
        total += w.s.borrow().tabs.len();
    }
    json!({
        "settings": &*s, "engines": address::ENGINES.map(|e| e.0), "suggests": (0..address::ENGINES.len()).map(|i| address::suggest_url(i, "").is_some()).collect::<Vec<_>>(), "version": env!("CARGO_PKG_VERSION"),
        "colors": COLORS.map(|c| json!({"name": c.0, "a": c.1.map(|v| v * 100.0), "z": c.2.map(|v| v * 100.0)})),
        "zen": store::zen_places().is_some(), "awake": awake, "tabs": total,
    })
}

fn handle(b: &Value, r: Reply) {
    let text = |k: &str| b[k].as_str().unwrap_or("").to_string();
    let ok = || json!({"ok": true});
    let win = app().front();
    let out = match b["cmd"].as_str().unwrap_or("") {
        "state" => state(),
        "set" => {
            {
                let mut s = app().settings.borrow_mut();
                let v = &b["value"];
                match b["key"].as_str().unwrap_or("") {
                    "engine" => s.engine = (v.as_u64().unwrap_or(0) as usize).min(address::ENGINES.len() - 1),
                    "sleep_minutes" => s.sleep_minutes = v.as_u64().unwrap_or(10).min(1440),
                    "compact" => s.compact = v.as_bool().unwrap_or(false),
                    "compact_hide" => s.compact_hide = v.as_u64().unwrap_or(0).min(2) as u8,
                    "tabs" => s.tabs = v.as_u64().unwrap_or(0).min(2) as u8,
                    "icons_only" => s.icons_only = v.as_bool().unwrap_or(false),
                    "margin" => s.margin = v.as_f64().unwrap_or(8.0).clamp(0.0, 24.0),
                    "corners" => s.corners = v.as_f64().unwrap_or(10.0).clamp(0.0, 24.0),
                    "row" => s.row = v.as_f64().unwrap_or(36.0).clamp(28.0, 48.0),
                    "tint" => s.tint = v.as_f64().unwrap_or(1.0).clamp(0.0, 3.0),
                    "top_bar" => s.top_bar = v.as_bool().unwrap_or(false),
                    "cookie_visits" => s.cookie_visits = v.as_i64().unwrap_or(10).clamp(1, 1000),
                    "updates" => s.updates = v.as_bool().unwrap_or(true),
                    "ext_icons" => s.ext_icons = v.as_bool().unwrap_or(true),
                    "new_tab_button" => s.new_tab_button = v.as_bool().unwrap_or(true),
                    "close_left" => s.close_left = v.as_bool().unwrap_or(false),
                    "motion" => s.motion = v.as_bool().unwrap_or(false),
                    "recent_tabs" => s.recent_tabs = v.as_bool().unwrap_or(false),
                    "look" => s.look = v.as_u64().unwrap_or(0).min(2) as usize,
                    "offer_passwords" => s.offer_passwords = v.as_bool().unwrap_or(true),
                    "passkeys" => s.passkeys = v.as_bool().unwrap_or(false),
                    "no_track" => s.no_track = v.as_bool().unwrap_or(true),
                    "suggest" => s.suggest = v.as_bool().unwrap_or(false),
                    "block_ads" => s.block_ads = v.as_bool().unwrap_or(true),
                    "ad_exceptions" => {
                        let h = v.as_str().unwrap_or("");
                        s.ad_exceptions.retain(|e| e != h)
                    }
                    _ => {}
                }
            }
            app().settings_changed();
            if ["block_ads", "ad_exceptions"].iter().any(|k| b["key"] == **k) {
                app().wins().iter().for_each(|w| w.resync_rules());
            }
            state()
        }
        "history" => json!(app().store.history(&text("q"), 400)),
        "bookmarks" => json!(app().store.bookmarks(&text("q"))),
        "forget" => {
            app().store.forget(&text("url"));
            app().forget_unused_sites();
            ok()
        }
        "count_history" | "clear_history" => {
            // Both ends are asked for: a missing one must not turn into "everything".
            let (Some(from), Some(to)) = (b["from"].as_i64(), b["to"].as_i64()) else { return send(&r, json!({"error": "no period"})) };
            if b["cmd"] == "count_history" {
                json!({"n": app().store.count_history(from, to)})
            } else {
                let n = app().store.clear_history(from, to);
                app().forget_unused_sites();
                json!({"n": n})
            }
        }
        "cookies" => return crate::cookies::list(move |v| send(&r, v)),
        "clear_cookies" => {
            let names = b["names"].as_array().into_iter().flatten().filter_map(|n| n.as_str()).map(str::to_string).collect();
            return crate::cookies::clear(names, move |v| send(&r, v));
        }
        "keep_cookies" => {
            app().keep_cookies(&text("name"), b["on"].as_bool().unwrap_or(false));
            ok()
        }
        "color" => {
            if let Some(w) = win {
                let ws = w.s.borrow().ws;
                match b["pick"].as_str() {
                    Some(p) => crate::sidebar::pick_color(&w, ws, p == "end"),
                    None => crate::sidebar::set_color(&w, ws, (b["preset"].as_u64().unwrap_or(0) as usize).min(COLORS.len() - 1)),
                }
            }
            ok()
        }
        "clear_sites" => {
            let types = unsafe { WKWebsiteDataStore::allWebsiteDataTypes(mtm()) };
            let clear = move |d: &WKWebsiteDataStore| {
                let done = RcBlock::new(|| {});
                unsafe { d.removeDataOfTypes_modifiedSince_completionHandler(&types, &NSDate::distantPast(), &done) };
            };
            let shared = unsafe { WKWebsiteDataStore::defaultDataStore(mtm()) };
            clear(&shared);
            // Every separate store on disk, also those of windows and workspaces that are gone.
            let b = RcBlock::new(move |ids: std::ptr::NonNull<NSArray<NSUUID>>| {
                for u in unsafe { ids.as_ref() }.iter() {
                    let own = unsafe { WKWebsiteDataStore::dataStoreForIdentifier(&u, mtm()) };
                    clear(&own);
                }
            });
            unsafe { WKWebsiteDataStore::fetchAllDataStoreIdentifiers(&b, mtm()) };
            ok()
        }
        "unbookmark" => {
            app().store.bookmark(&text("url"), "", false);
            ok()
        }
        "open" => {
            let u = text("url");
            if let Some(w) = win.filter(|_| u.starts_with("http")) {
                w.open(&u, None, true);
            }
            ok()
        }
        "page" => {
            if let Some(w) = win {
                w.show_page(&text("name"));
            }
            ok()
        }
        "downloads" => {
            let d = app().downloads.borrow();
            json!(d.iter().map(|d| json!({"id": d.n.to_string(), "extension": matches!(d.path.extension().and_then(|e| e.to_str()), Some("xpi" | "crx")), "name": d.path.file_name().unwrap_or_default().to_string_lossy(), "state": d.state, "progress": d.progress(), "from": address::pretty(&d.url)})).collect::<Vec<_>>())
        }
        "open_file" | "reveal" | "cancel" | "install" => {
            app().download_act(text("id").parse().unwrap_or(0), b["cmd"].as_str().map_or("", |c| if c == "open_file" { "open" } else { c }));
            ok()
        }
        "extensions" => {
            let e = app().ext.errors.borrow();
            json!(app().ext.recs().iter().map(|x| json!({"id": x.id, "name": x.name, "version": x.version, "enabled": x.enabled, "private": x.private, "error": e.get(&x.id).cloned().or_else(|| app().ext.trouble(&x.id))})).collect::<Vec<_>>())
        }
        "ext_add" => {
            if let Some(w) = win {
                app().ext.pick_file(&w);
            }
            ok()
        }
        "ext_enable" => {
            app().ext.set_enabled(&text("id"), b["on"].as_bool().unwrap_or(false));
            ok()
        }
        "ext_private" => {
            app().ext.set_private(&text("id"), b["on"].as_bool().unwrap_or(false));
            ok()
        }
        "ext_options" => {
            if let Some(w) = win {
                app().ext.options(&w, &text("id"));
            }
            ok()
        }
        "ext_remove" => {
            app().ext.remove(&text("id"));
            ok()
        }
        "import_zen" => app().import_zen().unwrap_or_else(|e| json!({"error": e})),
        "update_filters" => {
            return app().update_filters(move |x| send(&r, match x {
                Ok(()) => state(),
                Err(e) => json!({"error": e}),
            }));
        }
        "check_update" => return crate::update::check(true, move |t| send(&r, json!({"text": t}))),
        "make_default" => {
            let me = NSBundle::mainBundle().bundleURL();
            let b = RcBlock::new(|e: *mut NSError| if let Some(e) = unsafe { e.as_ref() } { eprintln!("default browser: {}", e.localizedDescription()) });
            for s in ["http", "https"] {
                NSWorkspace::sharedWorkspace().setDefaultApplicationAtURL_toOpenURLsWithScheme_completionHandler(&me, &ns(s), Some(&b));
            }
            ok()
        }
        _ => json!({"error": "unknown command"}),
    };
    send(&r, out);
}
