//! Brume: a light, vertical-tab browser for macOS.
mod adblock;
mod address;
mod app;
mod bar;
mod cookies;
mod downloads;
mod ext;
mod model;
mod pages;
mod passkey;
mod sidebar;
mod store;
mod update;
mod util;
mod views;
mod web;
mod win;
mod zen;

use app::app;
use block2::RcBlock;
use objc2::rc::Retained;
use objc2::runtime::{NSObject, NSObjectProtocol, ProtocolObject};
use objc2::{DefinedClass, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::*;
use objc2_foundation::*;
use std::cell::RefCell;
use std::ptr::NonNull;
use std::rc::Rc;
use util::*;
use win::Win;

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "BrumeAppDelegate"]
    #[ivars = RefCell<Vec<String>>]
    struct Delegate;
    unsafe impl NSObjectProtocol for Delegate {}
    unsafe impl NSApplicationDelegate for Delegate {
        #[unsafe(method(applicationDidFinishLaunching:))]
        fn launched(&self, _n: &NSNotification) {
            menus();
            app::start();
            watch_events();
            for u in self.ivars().take() { app().open_external(&u) }
            update::watch();
        }
        #[unsafe(method(application:openURLs:))]
        fn open(&self, _a: &NSApplication, urls: &NSArray<NSURL>) {
            for u in urls.iter().map(|u| url_str(&u)) {
                // Links can arrive before the app has finished starting.
                if !["http", "https", "file"].contains(&u.split(':').next().unwrap_or("")) { continue }
                if app::started() { app().open_external(&u) } else { self.ivars().borrow_mut().push(u) }
            }
        }
        #[unsafe(method(applicationShouldHandleReopen:hasVisibleWindows:))]
        fn reopen(&self, _a: &NSApplication, any: bool) -> bool {
            if !any && app::started() && app().wins().is_empty() { app().reopen_window(); }
            true
        }
        #[unsafe(method(applicationShouldTerminate:))]
        fn may_quit(&self, _a: &NSApplication) -> NSApplicationTerminateReply {
            let n = if app::started() { app().downloads.borrow().iter().filter(|d| d.state == "running").count() } else { 0 };
            if n == 0 { return NSApplicationTerminateReply::TerminateNow }
            let a = NSAlert::new(mtm());
            a.setMessageText(&ns("Quit while downloading?"));
            a.setInformativeText(&ns(&if n == 1 { "1 download will be stopped.".to_string() } else { format!("{n} downloads will be stopped.") }));
            a.addButtonWithTitle(&ns("Keep Downloading"));
            a.addButtonWithTitle(&ns("Quit"));
            if a.runModal() == NSAlertSecondButtonReturn { NSApplicationTerminateReply::TerminateNow } else { NSApplicationTerminateReply::TerminateCancel }
        }
        #[unsafe(method(applicationWillTerminate:))]
        fn quitting(&self, _n: &NSNotification) { app().quit() }
        #[unsafe(method(applicationSupportsSecureRestorableState:))]
        fn secure(&self, _a: &NSApplication) -> bool { true }
    }
);

/// Pointer, trackpad and shortcut handling that must run before the page sees the event.
fn watch_events() {
    let mask = NSEventMask::MouseMoved | NSEventMask::LeftMouseDown | NSEventMask::ScrollWheel | NSEventMask::KeyDown | NSEventMask::FlagsChanged;
    let b = RcBlock::new(|e: NonNull<NSEvent>| -> *mut NSEvent {
        let ev = unsafe { e.as_ref() };
        let w = app().wins().into_iter().find(|w| ev.windowNumber() == w.ns.windowNumber());
        let Some(w) = w else { return e.as_ptr() };
        let used = match ev.r#type() {
            NSEventType::MouseMoved => {
                w.mouse_at(ev.locationInWindow());
                false
            }
            NSEventType::LeftMouseDown => {
                w.dls.clicked(&w, ev.locationInWindow());
                w.pane_clicked(ev.locationInWindow());
                false
            }
            NSEventType::ScrollWheel => w.side.scrolled(&w, ev),
            NSEventType::FlagsChanged => {
                if !ev.modifierFlags().contains(NSEventModifierFlags::Control) { w.switch.commit(&w) }
                false
            }
            NSEventType::KeyDown => key(&w, ev),
            _ => false,
        };
        if used { std::ptr::null_mut() } else { e.as_ptr() }
    });
    let m = unsafe { NSEvent::addLocalMonitorForEventsMatchingMask_handler(mask, &b) };
    // Watches for as long as the app runs.
    std::mem::forget(m);
}

fn key(w: &Rc<Win>, e: &NSEvent) -> bool {
    let m = e.modifierFlags();
    let (ctrl, shift) = (m.contains(NSEventModifierFlags::Control), m.contains(NSEventModifierFlags::Shift));
    const TAB: u16 = 48;
    const ESC: u16 = 53;
    if e.keyCode() == ESC && w.switch.cancel() {
        return true;
    }
    if e.keyCode() == ESC && w.dls.is_open() {
        w.dls.hide();
        return true;
    }
    if ctrl && e.keyCode() == TAB && app().settings.borrow().recent_tabs {
        w.switch.step(w, if shift { -1 } else { 1 });
        return true;
    }
    if ctrl && e.keyCode() == TAB {
        if let Some(t) = w.s.borrow().cycle(if shift { -1 } else { 1 }).map(|t| (t, w.clone())) {
            later(0.0, move || t.1.select(t.0));
        }
        return true;
    }
    if e.keyCode() == ESC && w.glance.borrow().is_some() && !w.bar.is_open() {
        w.close_glance(true);
        return true;
    }
    let any = NSEventModifierFlags::Command | NSEventModifierFlags::Control | NSEventModifierFlags::Option;
    m.intersects(any) && app().ext.key(e)
}

fn menus() {
    let cmd = NSEventModifierFlags::Command;
    let shift = cmd | NSEventModifierFlags::Shift;
    let opt = cmd | NSEventModifierFlags::Option;
    let ctrl = NSEventModifierFlags::Control;
    let bar = menu("");
    let add = |title: &str, items: Vec<Option<Retained<NSMenuItem>>>| {
        let m = menu(title);
        for i in items {
            m.addItem(&i.unwrap_or_else(|| NSMenuItem::separatorItem(mtm())));
        }
        bar.addItem(&submenu(title, &m));
        m
    };
    // Acts on the window in use, opening one if there is none.
    let on = |t: &str, k: &str, m, f: fn(&Rc<Win>)| {
        Some(item(t, k, m, move || {
            let w = app().front().unwrap_or_else(|| app().reopen_window());
            f(&w)
        }))
    };
    // Goes to whatever has focus: a page, or a text field.
    let std = |t: &str, k: &str, m, s| {
        let i = unsafe { NSMenuItem::initWithTitle_action_keyEquivalent(NSMenuItem::alloc(mtm()), &ns(t), Some(s), &ns(k)) };
        i.setKeyEquivalentModifierMask(m);
        Some(i)
    };

    add("Brume", vec![
        std("About Brume", "", cmd, sel!(orderFrontStandardAboutPanel:)),
        on("Check for Updates…", "", cmd, |w| {
            let w = w.id;
            update::check(true, move |t| if let Some(w) = app().win(w) { w.toast(t) })
        }),
        None,
        on("Settings…", ",", cmd, |w| w.show_page("settings")),
        on("Extensions", "a", shift, |w| w.show_page("extensions")),
        None,
        std("Hide Brume", "h", cmd, sel!(hide:)),
        std("Hide Others", "h", opt, sel!(hideOtherApplications:)),
        None,
        std("Quit Brume", "q", cmd, sel!(terminate:)),
    ]);
    add("File", vec![
        on("New Tab", "t", cmd, |w| w.bar.open(w, false)),
        on("Open Address…", "l", cmd, |w| w.bar.open(w, true)),
        // With no normal window left, this is how the saved one comes back: an empty one would replace it.
        Some(item("New Window", "n", cmd, || if app().wins().iter().any(|w| !w.private) { app().new_window(false, None, None); } else { app().reopen_window(); })),
        Some(item("New Private Window", "n", shift, || { app().new_window(true, None, None); })),
        on("New Workspace…", "", cmd, sidebar::new_ws),
        on("New Folder…", "", cmd, |w| sidebar::new_folder(w, None)),
        None,
        on("Close Tab", "w", cmd, |w| match w.glance.borrow().as_ref().map(|g| g.tab).or(w.active()) {
            Some(t) => { let w = w.clone(); later(0.0, move || w.close_tab(t, false)) }
            None => w.ns.performClose(None),
        }),
        on("Reopen Closed Tab", "t", shift, |w| w.reopen_tab()),
        std("Close Window", "w", shift, sel!(performClose:)),
        None,
        on("Print…", "p", cmd, |w| w.print()),
    ]);
    add("Edit", vec![
        std("Undo", "z", cmd, sel!(undo:)),
        std("Redo", "z", shift, sel!(redo:)),
        None,
        std("Cut", "x", cmd, sel!(cut:)),
        std("Copy", "c", cmd, sel!(copy:)),
        std("Paste", "v", cmd, sel!(paste:)),
        std("Paste and Match Style", "v", shift, sel!(pasteAsPlainText:)),
        std("Select All", "a", cmd, sel!(selectAll:)),
        None,
        on("Copy Page Link", "c", shift, |w| if let Some(u) = w.active().and_then(|a| w.tab_url(a)) { copy(&u); w.toast("Link copied") }),
        on("Fill Password…", "p", opt, |w| w.fill_password()),
        None,
        on("Find…", "f", cmd, |w| w.find.show(w)),
        on("Find Next", "g", cmd, |w| w.find.run(w, false)),
        on("Find Previous", "g", shift, |w| w.find.run(w, true)),
    ]);
    add("View", vec![
        on("Compact Mode", "s", cmd, |w| w.toggle_compact()),
        on("Show or Hide What Compact Mode Hides", "s", opt, |w| w.toggle_reveal()),
        None,
        on("Reload", "r", cmd, |w| if let Some(l) = w.focused_live() { unsafe { l.web.reload() }; }),
        on("Reload Without Cache", "r", shift, |w| if let Some(l) = w.focused_live() { unsafe { l.web.reloadFromOrigin() }; }),
        on("Back", "[", cmd, |w| if let Some(l) = w.focused_live() { unsafe { l.web.goBack() }; }),
        on("Forward", "]", cmd, |w| if let Some(l) = w.focused_live() { unsafe { l.web.goForward() }; }),
        None,
        on("Zoom In", "+", cmd, |w| w.zoom(Some(1.1))),
        on("Zoom Out", "-", cmd, |w| w.zoom(Some(1.0 / 1.1))),
        on("Actual Size", "0", cmd, |w| w.zoom(None)),
        None,
        on("Picture in Picture", "p", shift, |w| w.picture_in_picture()),
        on("Split with Last Used Tab", "v", opt, |w| {
            let v = w.s.borrow().recent();
            let other = v.iter().skip(1).find(|t| w.active().is_some_and(|a| w.s.borrow().split_of(a).is_none_or(|s| !s.tabs.contains(t)))).copied();
            match (w.active(), other) { (Some(a), Some(t)) => w.split(a, t, None), _ => w.toast("Open another tab first") }
        }),
        on("Remove Tab from Split", "u", opt, |w| if let Some(a) = w.active() { w.s.borrow_mut().unsplit(a); w.select(a); w.layout(false) }),
        std("Enter Full Screen", "f", cmd | ctrl, sel!(toggleFullScreen:)),
    ]);
    let mut tabs = vec![
        on("Next Tab", "\u{f701}", opt, |w| step(w, 1)),
        on("Previous Tab", "\u{f700}", opt, |w| step(w, -1)),
        on("Next Workspace", "\u{f703}", opt, |w| step_ws(w, 1)),
        on("Previous Workspace", "\u{f702}", opt, |w| step_ws(w, -1)),
        None,
        on("Pin or Unpin Tab", "d", shift, |w| {
            use model::Section::*;
            let Some(a) = w.active() else { return };
            let to = match w.s.borrow().tab(a).map(|t| t.section) { Some(Normal) => Pinned, _ => Normal };
            w.s.borrow_mut().place(a, to, None, None);
            w.refresh(true)
        }),
        on("Put Other Tabs to Sleep", "", cmd, |w| {
            let shown = w.visible();
            for (t, _) in w.lives().into_iter().filter(|t| !shown.contains(&t.0)) { w.try_sleep(t, false) }
        }),
        None,
    ];
    for n in 1..=9usize {
        let k = n.to_string();
        tabs.push(Some(item(&format!("Tab {n}"), &k, cmd, move || {
            let Some(w) = app().front() else { return };
            let v = { let s = w.s.borrow(); s.visual_order(s.ws) };
            if let Some(t) = if n == 9 { v.last() } else { v.get(n - 1) } { w.select(*t) }
        })));
    }
    let go = menu("");
    for n in 1..=9usize {
        go.addItem(&item(&format!("Workspace {n}"), &n.to_string(), ctrl, move || {
            let Some(w) = app().front() else { return };
            let to = w.s.borrow().workspaces.get(n - 1).map(|x| x.id);
            if let Some(to) = to { w.switch_ws(to) }
        }));
    }
    tabs.push(Some(submenu("Go to Workspace", &go)));
    add("Tabs", tabs);
    let clear = menu("");
    for (t, secs) in sidebar::PERIODS {
        clear.addItem(&plain(t, move || sidebar::clear_history(&app().front().unwrap_or_else(|| app().reopen_window()), t, secs)));
    }
    clear.addItem(&NSMenuItem::separatorItem(mtm()));
    clear.addItem(&on("Other Period…", "\u{8}", shift, |w| w.show_page("history")).unwrap());
    add("History", vec![
        on("Show History", "y", cmd, |w| w.show_page("history")),
        Some(submenu("Clear History", &clear)),
        on("Clear Cookies…", "", cmd, |w| w.show_page("cookies")),
        None,
        on("Bookmark This Page", "d", cmd, |w| w.toggle_bookmark()),
        on("Show Bookmarks", "b", cmd, |w| w.show_page("bookmarks")),
        on("Downloads", "j", cmd, |w| w.show_page("downloads")),
    ]);
    let w = add("Window", vec![std("Minimize", "m", cmd, sel!(performMiniaturize:)), std("Zoom", "", cmd, sel!(performZoom:))]);
    let a = NSApplication::sharedApplication(mtm());
    a.setMainMenu(Some(&bar));
    a.setWindowsMenu(Some(&w));
}

fn step(w: &Rc<Win>, d: isize) {
    let t = w.s.borrow().cycle(d);
    if let Some(t) = t {
        w.select(t)
    }
}
fn step_ws(w: &Rc<Win>, d: isize) {
    let to = {
        let s = w.s.borrow();
        let i = s.workspaces.iter().position(|x| x.id == s.ws).unwrap_or(0) as isize;
        s.workspaces[(i + d).rem_euclid(s.workspaces.len() as isize) as usize].id
    };
    w.switch_ws(to)
}

fn main() {
    if std::env::args().nth(1).as_deref() == Some("--passkey") {
        return passkey::helper();
    }
    let a = NSApplication::sharedApplication(mtm());
    a.setActivationPolicy(NSApplicationActivationPolicy::Regular);
    let d = Delegate::alloc(mtm()).set_ivars(RefCell::default());
    let d: Retained<Delegate> = unsafe { msg_send![super(d), init] };
    a.setDelegate(Some(ProtocolObject::from_ref(&*d)));
    a.run();
}
