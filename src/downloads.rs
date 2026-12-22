//! The small list that opens from the downloads button. Files can be dragged out of it, onto a page for example.
use crate::app::app;
use crate::sidebar::with;
use crate::util::*;
use crate::views::{Btn, Pan, Row, RowData, RowEvents};
use crate::win::Win;
use objc2::DefinedClass;
use objc2::rc::Retained;
use objc2_app_kit::*;
use objc2_core_foundation::{CGPoint, CGSize};
use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;

const WIDTH: f64 = 340.0;
const LINE: f64 = 38.0;
/// The rest is on the Downloads page.
const MAX: usize = 8;

struct Line {
    n: usize,
    state: &'static str,
    icon: Retained<NSImage>,
    row: Retained<Row>,
    show: Retained<Btn>,
}

pub struct Downloads {
    win: u64,
    pub pan: Retained<Pan>,
    blur: Retained<NSVisualEffectView>,
    none: Retained<NSTextField>,
    all: Retained<Btn>,
    lines: RefCell<Vec<Line>>,
}

struct File {
    win: u64,
    n: usize,
}
impl File {
    fn state(&self) -> &'static str {
        app().downloads.borrow().iter().find(|d| d.n == self.n).map_or("", |d| d.state)
    }
}
impl RowEvents for File {
    fn click(&self) {
        if self.state() == "done" {
            with(self.win, |w| w.dls.hide());
            app().download_act(self.n, "open");
        }
    }
    fn close(&self) {
        app().download_act(self.n, if self.state() == "running" { "cancel" } else { "remove" });
    }
    fn close_tip(&self) -> &'static str {
        "Cancel, or remove from this list"
    }
    fn audio(&self) {}
    fn menu(&self) -> Option<Retained<NSMenu>> {
        let (m, n) = (menu(""), self.n);
        let acts: &[(&str, &str)] = match self.state() {
            "running" => &[("Cancel", "cancel")],
            "done" => &[("Open", "open"), ("Show in Finder", "reveal"), ("Remove from List", "remove")],
            _ => &[("Remove from List", "remove")],
        };
        for (t, a) in acts.iter().copied() {
            m.addItem(&plain(t, move || app().download_act(n, a)));
        }
        Some(m)
    }
    fn file(&self) -> Option<PathBuf> {
        app().downloads.borrow().iter().find(|d| d.n == self.n && d.state == "done").map(|d| d.path.clone()).filter(|p| p.exists())
    }
    /// The file left the list: out of the way, so that it can be dropped on what is behind.
    fn drag(&self, _p: CGPoint) {
        let win = self.win;
        later(0.25, move || with(win, |w| w.dls.hide()));
    }
}

impl Downloads {
    pub fn new(win: u64) -> Downloads {
        let pan = Pan::new(rect(0.0, 0.0, WIDTH, 10.0));
        pan.ivars().fixed.set(true);
        pan.setHidden(true);
        let l = layer(&pan);
        l.setShadowOpacity(0.35);
        l.setShadowRadius(20.0);
        l.setShadowOffset(CGSize::new(0.0, 4.0));
        let blur = panel(14.0);
        pan.addSubview(&blur);
        let none = label(12.0, false);
        none.setTextColor(Some(&NSColor::secondaryLabelColor()));
        none.setStringValue(&ns("Files you download appear here until you quit."));
        pan.addSubview(&none);
        let all = Btn::new("list.bullet", 11.0, "Show all downloads", move || with(win, |w| {
            w.dls.hide();
            w.show_page("downloads")
        }));
        all.set_text("Show All Downloads");
        pan.addSubview(&all);
        Downloads { win, pan, blur, none, all, lines: RefCell::default() }
    }

    pub fn is_open(&self) -> bool {
        !self.pan.isHidden()
    }
    pub fn hide(&self) {
        self.pan.setHidden(true);
    }
    pub fn toggle(&self, w: &Rc<Win>) {
        if self.is_open() {
            return self.hide();
        }
        self.pan.setHidden(false);
        self.refresh(w);
        fade(&self.pan);
        self.follow();
    }

    /// Keeps the progress moving while the list is open.
    fn follow(&self) {
        let win = self.win;
        later(0.5, move || with(win, |w| {
            if w.dls.is_open() && app().downloads.borrow().iter().any(|d| d.state == "running") {
                w.dls.refresh(w);
                w.dls.follow();
            }
        }));
    }

    pub fn refresh(&self, w: &Rc<Win>) {
        if !self.is_open() {
            return;
        }
        let files: Vec<(usize, &'static str, PathBuf, f64)> = app().downloads.borrow().iter().take(MAX).map(|d| (d.n, d.state, d.path.clone(), d.progress())).collect();
        let mut old = self.lines.take();
        let mut new = vec![];
        for (n, state, path, _) in &files {
            // A finished file gets the icon of its kind.
            let icon = || NSWorkspace::sharedWorkspace().iconForFile(&ns(&path.to_string_lossy()));
            new.push(match old.iter().position(|l| l.n == *n).map(|i| old.remove(i)) {
                Some(l) if l.state == *state => l,
                Some(l) => Line { state, icon: icon(), ..l },
                None => {
                    let (row, n) = (Row::new(Rc::new(File { win: self.win, n: *n })), *n);
                    let show = Btn::new("magnifyingglass", 11.0, "Show in Finder", move || app().download_act(n, "reveal"));
                    self.pan.addSubview(&row);
                    self.pan.addSubview(&show);
                    Line { n, state, icon: icon(), row, show }
                }
            });
        }
        for l in old {
            l.row.removeFromSuperview();
            l.show.removeFromSuperview();
        }
        for (i, (l, (_, state, path, done))) in new.iter().zip(&files).enumerate() {
            let name = path.file_name().unwrap_or_default().to_string_lossy();
            let ready = *state == "done" && path.exists();
            let text = match *state {
                "running" => format!("{}%  \u{2014}  {name}", (done * 100.0) as i32),
                "done" if ready => name.to_string(),
                "done" => format!("Moved or deleted  \u{2014}  {name}"),
                "failed" => format!("Failed  \u{2014}  {name}"),
                _ => format!("Cancelled  \u{2014}  {name}"),
            };
            l.show.setHidden(!ready);
            let y = 8.0 + i as f64 * LINE;
            l.row.setFrame(rect(8.0, y, WIDTH - 16.0 - if ready { 32.0 } else { 0.0 }, LINE - 2.0));
            l.show.setFrame(rect(WIDTH - 38.0, y + 3.0, 30.0, 30.0));
            l.row.update(RowData { text, icon: Some(l.icon.clone()), closable: true, asleep: !ready && *state != "running", loading: *state == "running", ..Default::default() });
        }
        self.lines.replace(new);
        self.none.setHidden(!files.is_empty());
        self.place(w);
    }

    /// Beside the button, on the side with room.
    pub fn place(&self, w: &Rc<Win>) {
        let n = self.lines.borrow().len().max(1) as f64;
        let h = n * LINE + 54.0;
        self.blur.setFrame(rect(0.0, 0.0, WIDTH, h));
        self.none.setFrame(rect(18.0, 18.0, WIDTH - 36.0, 18.0));
        self.all.setFrame(rect(8.0, h - 38.0, WIDTH - 16.0, 30.0));
        shadow_path(&self.pan, CGSize::new(WIDTH, h), 14.0, false);
        let (b, at) = (w.root.bounds().size, w.side.downloads_at(&w.root));
        let y = if at.origin.y > b.height / 2.0 { at.origin.y - h - 6.0 } else { at.origin.y + at.size.height + 6.0 };
        self.pan.setFrame(rect(at.origin.x.min(b.width - WIDTH - 8.0).max(8.0), y.min(b.height - h - 8.0).max(8.0), WIDTH, h));
    }

    /// A click anywhere else closes the list. The button does so by itself.
    pub fn clicked(&self, w: &Rc<Win>, p: CGPoint) {
        let p = w.root.convertPoint_fromView(p, None);
        let on = |r: objc2_core_foundation::CGRect| p.x >= r.origin.x && p.y >= r.origin.y && p.x < r.origin.x + r.size.width && p.y < r.origin.y + r.size.height;
        if self.is_open() && !on(self.pan.frame()) && !on(w.side.downloads_at(&w.root)) {
            self.hide();
        }
    }
}
