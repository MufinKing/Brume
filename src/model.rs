//! Tabs, folders, workspaces and splits. No AppKit here, so all of it is testable.
use serde::{Deserialize, Serialize};

pub type Id = u64;

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug)]
pub enum Section {
    Essential,
    Pinned,
    Normal,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Tab {
    pub id: Id,
    pub url: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub custom_title: Option<String>,
    pub section: Section,
    /// Workspace. Ignored for essentials, which show in every workspace.
    pub ws: Id,
    #[serde(default)]
    pub folder: Option<Id>,
    /// Where a pinned tab returns to when it is closed.
    #[serde(default)]
    pub home: Option<String>,
    /// Logical clock of the last activation: larger is more recent.
    #[serde(default)]
    pub used: u64,
}

impl Tab {
    pub fn label(&self) -> &str {
        match &self.custom_title {
            Some(t) if !t.is_empty() => t,
            _ if !self.title.is_empty() => &self.title,
            _ if self.url.is_empty() => "New Tab",
            _ => &self.url,
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Folder {
    pub id: Id,
    pub name: String,
    pub ws: Id,
    pub open: bool,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Workspace {
    pub id: Id,
    pub name: String,
    pub icon: String,
    pub color: usize,
    /// UUID of a separate cookie store, when logins are kept apart.
    #[serde(default)]
    pub profile: Option<String>,
    #[serde(default)]
    pub active: Option<Id>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Split {
    pub tabs: Vec<Id>,
    pub weights: Vec<f64>,
    pub stacked: bool,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Session {
    pub next: Id,
    pub clock: u64,
    pub workspaces: Vec<Workspace>,
    pub folders: Vec<Folder>,
    pub tabs: Vec<Tab>,
    pub splits: Vec<Split>,
    pub ws: Id,
    #[serde(skip)]
    /// Closed tabs, one entry per action, so closing many at once comes back at once.
    pub closed: Vec<Vec<Tab>>,
}

pub const MAX_PANES: usize = 4;

impl Default for Session {
    fn default() -> Self {
        let ws = Workspace { id: 1, name: "Home".into(), icon: "house.fill".into(), color: 0, profile: None, active: None };
        Session { next: 2, clock: 0, workspaces: vec![ws], folders: vec![], tabs: vec![], splits: vec![], ws: 1, closed: vec![] }
    }
}

impl Session {
    pub fn new_id(&mut self) -> Id {
        self.next += 1;
        self.next - 1
    }
    pub fn tab(&self, id: Id) -> Option<&Tab> {
        self.tabs.iter().find(|t| t.id == id)
    }
    pub fn tab_mut(&mut self, id: Id) -> Option<&mut Tab> {
        self.tabs.iter_mut().find(|t| t.id == id)
    }
    pub fn cur_ws(&self) -> &Workspace {
        self.workspaces.iter().find(|w| w.id == self.ws).unwrap_or(&self.workspaces[0])
    }
    pub fn ws_mut(&mut self, id: Id) -> Option<&mut Workspace> {
        self.workspaces.iter_mut().find(|w| w.id == id)
    }
    pub fn active(&self) -> Option<Id> {
        self.cur_ws().active
    }
    fn in_ws(t: &Tab, ws: Id) -> bool {
        t.section == Section::Essential || t.ws == ws
    }
    pub fn list(&self, ws: Id, s: Section) -> Vec<&Tab> {
        self.tabs.iter().filter(|t| t.section == s && Self::in_ws(t, ws)).collect()
    }
    /// Tabs top to bottom as the sidebar shows them.
    pub fn visual_order(&self, ws: Id) -> Vec<Id> {
        let mut v: Vec<Id> = self.list(ws, Section::Essential).iter().map(|t| t.id).collect();
        for f in self.folders.iter().filter(|f| f.ws == ws) {
            v.extend(self.tabs.iter().filter(|t| t.folder == Some(f.id)).map(|t| t.id));
        }
        v.extend(self.list(ws, Section::Pinned).iter().filter(|t| t.folder.is_none()).map(|t| t.id));
        v.extend(self.list(ws, Section::Normal).iter().map(|t| t.id));
        v
    }

    pub fn add_tab(&mut self, url: &str, ws: Id, after: Option<Id>) -> Id {
        let id = self.new_id();
        let tab = Tab { id, url: url.into(), title: String::new(), custom_title: None, section: Section::Normal, ws, folder: None, home: None, used: 0 };
        // Links opened from a tab go right after it; everything else goes on top, as in Zen.
        let at = after
            .and_then(|a| self.tabs.iter().position(|t| t.id == a && t.section == Section::Normal))
            .map(|i| i + 1)
            .or_else(|| self.tabs.iter().position(|t| t.section == Section::Normal && t.ws == ws))
            .unwrap_or(self.tabs.len());
        self.tabs.insert(at, tab);
        id
    }

    /// Makes `id` active, following it to its own workspace.
    pub fn activate(&mut self, id: Id) -> bool {
        let Some(t) = self.tab(id) else { return false };
        let ws = if t.section == Section::Essential { self.ws } else { t.ws };
        self.clock += 1;
        let c = self.clock;
        self.tab_mut(id).unwrap().used = c;
        self.ws = ws;
        if let Some(w) = self.ws_mut(ws) {
            w.active = Some(id);
        }
        true
    }

    /// Removes a tab and picks the most recently used one left in each workspace that showed it.
    pub fn remove(&mut self, ids: &[Id]) {
        for id in ids {
            self.unsplit(*id);
        }
        let (gone, kept): (Vec<Tab>, Vec<Tab>) = std::mem::take(&mut self.tabs).into_iter().partition(|t| ids.contains(&t.id));
        self.tabs = kept;
        for id in ids {
            self.replace_active(*id);
        }
        let gone: Vec<Tab> = gone.into_iter().filter(|t| !t.url.is_empty()).collect();
        if !gone.is_empty() {
            self.closed.push(gone);
            if self.closed.len() > 50 {
                self.closed.remove(0);
            }
        }
    }

    /// Moves every workspace showing `id` to its most recently used other tab.
    pub fn replace_active(&mut self, id: Id) {
        for w in 0..self.workspaces.len() {
            if self.workspaces[w].active == Some(id) {
                let ws = self.workspaces[w].id;
                self.workspaces[w].active =
                    self.tabs.iter().filter(|t| t.id != id && t.used > 0 && Self::in_ws(t, ws)).max_by_key(|t| t.used).map(|t| t.id);
            }
        }
    }

    pub fn reopen(&mut self) -> Vec<Id> {
        let mut ids = vec![];
        for mut t in self.closed.pop().unwrap_or_default() {
            if !self.workspaces.iter().any(|w| w.id == t.ws) {
                t.ws = self.ws;
            }
            if !self.folders.iter().any(|f| Some(f.id) == t.folder) {
                t.folder = None;
            }
            t.id = self.new_id();
            ids.push(t.id);
            self.tabs.push(t);
        }
        ids
    }

    /// Moves a tab to a section, before `before` or at the end.
    pub fn place(&mut self, id: Id, section: Section, folder: Option<Id>, before: Option<Id>) {
        if before == Some(id) {
            return;
        }
        let Some(i) = self.tabs.iter().position(|t| t.id == id) else { return };
        let mut t = self.tabs.remove(i);
        if t.section == Section::Essential && section != Section::Essential {
            t.ws = self.ws;
            for w in &mut self.workspaces {
                if w.id != t.ws && w.active == Some(id) {
                    w.active = None;
                }
            }
        }
        t.home = match section {
            Section::Normal => None,
            _ => t.home.or_else(|| Some(t.url.clone())),
        };
        t.section = section;
        t.folder = if section == Section::Pinned { folder } else { None };
        let at = before.and_then(|b| self.tabs.iter().position(|x| x.id == b)).unwrap_or(self.tabs.len());
        self.tabs.insert(at, t);
    }

    pub fn move_to_ws(&mut self, id: Id, ws: Id) {
        if !self.workspaces.iter().any(|w| w.id == ws) {
            return;
        }
        self.unsplit(id);
        self.replace_active(id);
        if let Some(t) = self.tab_mut(id) {
            t.ws = ws;
            t.folder = None;
            if t.section == Section::Essential {
                t.section = Section::Pinned;
            }
        }
    }

    pub fn cycle(&self, step: isize) -> Option<Id> {
        let v = self.visual_order(self.ws);
        if v.is_empty() {
            return None;
        }
        let i = self.active().and_then(|a| v.iter().position(|x| *x == a)).unwrap_or(0) as isize;
        Some(v[(i + step).rem_euclid(v.len() as isize) as usize])
    }

    /// This workspace's tabs, last used first, for Ctrl-Tab.
    pub fn recent(&self) -> Vec<Id> {
        let mut v = self.visual_order(self.ws);
        let a = self.active();
        v.sort_by_key(|id| (Some(*id) != a, std::cmp::Reverse(self.tab(*id).map_or(0, |t| t.used))));
        v
    }

    pub fn split_of(&self, id: Id) -> Option<&Split> {
        self.splits.iter().find(|s| s.tabs.contains(&id))
    }

    /// Shows `new` beside `base`. Fails when the split is full or the tabs are the same.
    pub fn split_with(&mut self, base: Id, new: Id, stacked: Option<bool>) -> bool {
        if base == new || self.tab(base).is_none() || self.tab(new).is_none() {
            return false;
        }
        if self.split_of(base).is_some_and(|s| s.tabs.len() >= MAX_PANES || s.tabs.contains(&new)) {
            return false;
        }
        self.unsplit(new);
        if let Some(s) = self.splits.iter_mut().find(|s| s.tabs.contains(&base)) {
            let at = s.tabs.iter().position(|t| *t == base).unwrap() + 1;
            s.tabs.insert(at, new);
            s.weights = vec![1.0; s.tabs.len()];
        } else {
            self.splits.push(Split { tabs: vec![base, new], weights: vec![1.0; 2], stacked: stacked.unwrap_or(false) });
        }
        true
    }

    pub fn unsplit(&mut self, id: Id) {
        for s in &mut self.splits {
            if let Some(i) = s.tabs.iter().position(|t| *t == id) {
                s.tabs.remove(i);
                s.weights.remove(i);
            }
        }
        self.splits.retain(|s| s.tabs.len() > 1);
    }

    /// Takes a tab out of its split. Gives the tab to show if it was the one in use: a neighbour, which stays in view.
    pub fn take_out(&mut self, id: Id) -> Option<Id> {
        let mate = self.split_of(id)?.tabs.iter().copied().find(|t| *t != id);
        self.unsplit(id);
        mate.filter(|_| self.active() == Some(id))
    }

    pub fn add_workspace(&mut self, name: &str, icon: &str, color: usize) -> Id {
        let id = self.new_id();
        self.workspaces.push(Workspace { id, name: name.into(), icon: icon.into(), color, profile: None, active: None });
        id
    }

    /// Deletes a workspace and returns the tabs that went with it. The last one cannot go.
    pub fn delete_workspace(&mut self, id: Id) -> Vec<Id> {
        if self.workspaces.len() < 2 {
            return vec![];
        }
        let gone: Vec<Id> = self.tabs.iter().filter(|t| t.ws == id && t.section != Section::Essential).map(|t| t.id).collect();
        self.remove(&gone);
        self.folders.retain(|f| f.ws != id);
        self.workspaces.retain(|w| w.id != id);
        if self.ws == id {
            self.ws = self.workspaces[0].id;
        }
        gone
    }

    /// Moves a folder up or down among the folders of its workspace.
    pub fn shift_folder(&mut self, id: Id, d: isize) {
        let Some(i) = self.folders.iter().position(|f| f.id == id) else { return };
        let same: Vec<usize> = (0..self.folders.len()).filter(|j| self.folders[*j].ws == self.folders[i].ws).collect();
        let at = same.iter().position(|j| *j == i).unwrap() as isize + d;
        if let Some(j) = usize::try_from(at).ok().and_then(|a| same.get(a)) {
            self.folders.swap(i, *j);
        }
    }
    pub fn move_folder(&mut self, id: Id, ws: Id) {
        if !self.workspaces.iter().any(|w| w.id == ws) {
            return;
        }
        let tabs: Vec<Id> = self.tabs.iter().filter(|t| t.folder == Some(id)).map(|t| t.id).collect();
        for t in tabs {
            self.move_to_ws(t, ws);
            self.tab_mut(t).unwrap().folder = Some(id);
        }
        if let Some(f) = self.folders.iter_mut().find(|f| f.id == id) {
            f.ws = ws;
        }
    }

    pub fn delete_folder(&mut self, id: Id) {
        self.folders.retain(|f| f.id != id);
        for t in &mut self.tabs {
            if t.folder == Some(id) {
                t.folder = None;
            }
        }
    }

    /// Repairs a session read from disk so the rest of the code can rely on it.
    pub fn sanitize(mut self) -> Self {
        if self.workspaces.is_empty() {
            self.workspaces = Session::default().workspaces;
        }
        let ws: Vec<Id> = self.workspaces.iter().map(|w| w.id).collect();
        if !ws.contains(&self.ws) {
            self.ws = ws[0];
        }
        self.folders.retain(|f| ws.contains(&f.ws));
        let folders: Vec<Id> = self.folders.iter().map(|f| f.id).collect();
        let mut seen = std::collections::HashSet::new();
        self.tabs.retain(|t| seen.insert(t.id) && !t.url.is_empty());
        for t in &mut self.tabs {
            if !ws.contains(&t.ws) {
                t.ws = ws[0];
            }
            t.folder = t.folder.filter(|f| t.section == Section::Pinned && folders.contains(f));
        }
        let ids = seen;
        for s in &mut self.splits {
            s.tabs.retain(|t| ids.contains(t));
            s.tabs.truncate(MAX_PANES);
            if s.weights.len() != s.tabs.len() || s.weights.iter().any(|w| !w.is_finite() || *w <= 0.0) {
                s.weights = vec![1.0; s.tabs.len()];
            }
        }
        self.splits.retain(|s| s.tabs.len() > 1);
        for w in &mut self.workspaces {
            w.active = w.active.filter(|a| self.tabs.iter().any(|t| t.id == *a && Self::in_ws(t, w.id)));
        }
        let max = self.tabs.iter().map(|t| t.id).chain(ws).chain(folders).max().unwrap_or(0);
        self.next = self.next.max(max + 1);
        self.clock = self.tabs.iter().map(|t| t.used).max().unwrap_or(0).max(self.clock);
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn closing_returns_to_last_used() {
        let mut s = Session::default();
        let a = s.add_tab("https://a", 1, None);
        let b = s.add_tab("https://b", 1, None);
        let c = s.add_tab("https://c", 1, None);
        for t in [a, b, c, a, c] {
            s.activate(t);
        }
        s.remove(&[c]);
        assert_eq!(s.active(), Some(a));
        let r = s.reopen()[0];
        assert_eq!(s.tab(r).unwrap().url, "https://c");
        // Many closed at once, past the limit on separate closings, come back together.
        let many: Vec<Id> = (0..60).map(|i| s.add_tab(&format!("https://{i}"), 1, None)).collect();
        s.remove(&many);
        assert_eq!((s.reopen().len(), s.tabs.len()), (60, 63));
    }

    #[test]
    fn essentials_show_everywhere_and_keep_their_home() {
        let mut s = Session::default();
        let w2 = s.add_workspace("Work", "briefcase", 1);
        let a = s.add_tab("https://a", 1, None);
        s.place(a, Section::Essential, None, None);
        assert_eq!(s.list(w2, Section::Essential).len(), 1);
        assert_eq!(s.tab(a).unwrap().home.as_deref(), Some("https://a"));
        s.ws = w2;
        s.activate(a);
        assert_eq!((s.ws, s.active()), (w2, Some(a)));
        s.place(a, Section::Normal, None, None);
        assert_eq!(s.tab(a).unwrap().ws, w2);
        assert!(s.tab(a).unwrap().home.is_none());
    }

    #[test]
    fn splits_grow_shrink_and_cap() {
        let mut s = Session::default();
        let t: Vec<Id> = (0..5).map(|i| s.add_tab(&format!("https://{i}"), 1, None)).collect();
        assert!(!s.split_with(t[0], t[0], None));
        for i in 1..4 {
            assert!(s.split_with(t[0], t[i], None));
        }
        assert!(!s.split_with(t[0], t[4], None));
        s.activate(t[2]);
        assert_eq!((s.take_out(t[1]), s.take_out(t[1]), s.take_out(t[2])), (None, None, Some(t[0])));
        for i in [2, 1] {
            assert!(s.split_with(t[0], t[i], None));
        }
        s.remove(&[t[1], t[2]]);
        assert_eq!(s.split_of(t[0]).unwrap().tabs, vec![t[0], t[3]]);
        s.unsplit(t[3]);
        assert!(s.splits.is_empty());
    }

    #[test]
    fn deleting_a_workspace_takes_its_tabs_but_not_the_last_one() {
        let mut s = Session::default();
        let w = s.add_workspace("W", "x", 0);
        s.add_tab("https://a", w, None);
        s.ws = w;
        assert_eq!(s.delete_workspace(w).len(), 1);
        assert_eq!(s.ws, 1);
        assert!(s.delete_workspace(1).is_empty());
        assert_eq!(s.workspaces.len(), 1);
    }

    #[test]
    fn folders_move_with_their_tabs() {
        let mut s = Session::default();
        let w = s.add_workspace("W", "x", 0);
        let a = s.add_tab("https://a", 1, None);
        for (id, ws) in [(100, 1), (101, w), (102, 1)] {
            s.folders.push(Folder { id, name: "f".into(), ws, open: true });
        }
        s.place(a, Section::Pinned, Some(102), None);
        s.shift_folder(102, 1);
        s.shift_folder(102, -1);
        assert_eq!(s.folders.iter().map(|f| f.id).collect::<Vec<_>>(), [102, 101, 100]);
        s.move_folder(102, w);
        assert_eq!((s.tab(a).unwrap().ws, s.tab(a).unwrap().folder, s.folders[0].ws), (w, Some(102), w));
    }

    #[test]
    fn sanitize_repairs_damage() {
        let mut s = Session::default();
        let a = s.add_tab("https://a", 99, None);
        s.tabs[0].folder = Some(42);
        s.splits.push(Split { tabs: vec![a, 1234], weights: vec![1.0], stacked: false });
        s.workspaces[0].active = Some(777);
        s.ws = 55;
        s.next = 0;
        let s = s.sanitize();
        assert_eq!((s.ws, s.tabs[0].ws, s.tabs[0].folder), (1, 1, None));
        assert!(s.splits.is_empty() && s.active().is_none() && s.next > a);
    }

    #[test]
    fn recent_starts_with_the_active_tab() {
        let mut s = Session::default();
        let t: Vec<Id> = (0..4).map(|i| s.add_tab(&format!("https://{i}"), 1, None)).collect();
        for i in [1, 3, 0] {
            s.activate(t[i]);
        }
        assert_eq!(s.recent(), [t[0], t[3], t[1], t[2]]);
    }

    #[test]
    fn cycle_wraps_in_visual_order() {
        let mut s = Session::default();
        let a = s.add_tab("https://a", 1, None);
        let b = s.add_tab("https://b", 1, None);
        s.place(a, Section::Pinned, None, None);
        s.activate(b);
        assert_eq!(s.cycle(1), Some(a));
        assert_eq!(s.cycle(-1), Some(a));
    }
}
