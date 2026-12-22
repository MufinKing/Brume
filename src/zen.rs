//! Reads a Zen profile: workspaces, tabs, folders and the settings Brume shares with it. Never writes to it.
use crate::model::{Folder, Id, Section, Session, Tab};
use crate::store::Settings;
use objc2_foundation::NSUUID;
use serde_json::Value;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// Mozilla's `mozLz40` container: a magic number, the unpacked size, then one LZ4 block.
fn unpack(b: &[u8]) -> Option<Vec<u8>> {
    let r = b.strip_prefix(b"mozLz40\0")?;
    let size = u32::from_le_bytes(r.get(..4)?.try_into().ok()?) as usize;
    let s = r.get(4..)?;
    if size > 256 << 20 {
        return None;
    }
    let mut o: Vec<u8> = Vec::new();
    let mut i = 0;
    let more = |i: &mut usize, mut n: usize| -> Option<usize> {
        if n == 15 {
            loop {
                let x = *s.get(*i)?;
                *i += 1;
                n += x as usize;
                if x != 255 {
                    break;
                }
            }
        }
        Some(n)
    };
    while i < s.len() {
        let t = s[i];
        i += 1;
        let n = more(&mut i, (t >> 4) as usize)?;
        o.extend_from_slice(s.get(i..i.checked_add(n)?)?);
        i += n;
        if i == s.len() {
            break;
        }
        let off = u16::from_le_bytes(s.get(i..i + 2)?.try_into().ok()?) as usize;
        i += 2;
        let n = more(&mut i, (t & 15) as usize)? + 4;
        let at = o.len().checked_sub(off).filter(|_| off > 0)?;
        if o.len() + n > size {
            return None;
        }
        // Copies may overlap what they are writing, so this goes byte by byte.
        for k in 0..n {
            o.push(o[at + k]);
        }
    }
    (o.len() == size).then_some(o)
}

/// An extension added to Zen.
#[derive(PartialEq, Debug)]
pub struct Addon {
    pub id: String,
    pub name: String,
    pub file: PathBuf,
    pub enabled: bool,
}
/// The extensions the user added, without the built-in ones, themes and dictionaries.
pub fn extensions(profile: &Path) -> Vec<Addon> {
    let v = std::fs::read(profile.join("extensions.json")).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
    addons(&v, &profile.join("extensions"))
}
fn addons(v: &Value, dir: &Path) -> Vec<Addon> {
    let own = |a: &&Value| a["type"] == "extension" && a["location"] == "app-profile";
    v["addons"].as_array().into_iter().flatten().filter(own).filter_map(|a| {
        let file = Path::new(a["path"].as_str()?).file_name()?;
        let id = a["id"].as_str()?;
        Some(Addon { id: id.into(), name: a["defaultLocale"]["name"].as_str().unwrap_or(id).into(), file: dir.join(file), enabled: a["active"] == true })
    }).collect()
}

pub fn session(profile: &Path) -> Option<Value> {
    serde_json::from_slice(&unpack(&std::fs::read(profile.join("zen-sessions.jsonlz4")).ok()?)?).ok()
}

/// Adds Zen's workspaces, folders and tabs. What is already there stays, and nothing is added twice.
/// Returns the addresses added.
pub fn merge(s: &mut Session, j: &Value, icons: &[(&str, &str)]) -> Vec<String> {
    let list = |k: &str| j[k].as_array().cloned().unwrap_or_default();
    let text = |v: &Value| v.as_str().unwrap_or("").trim().to_string();
    let mut spaces: HashMap<String, Id> = HashMap::new();
    for x in list("spaces") {
        let name = Some(text(&x["name"])).filter(|n| !n.is_empty()).unwrap_or("Workspace".into());
        let icon = |n: usize| icons.iter().find(|i| i.0.eq_ignore_ascii_case(&name)).unwrap_or(&icons[n % icons.len()]).1;
        let known = s.workspaces.iter().find(|w| w.name == name).map(|w| w.id);
        let id = known.unwrap_or_else(|| {
            let n = s.workspaces.len();
            // An untouched first workspace is taken over rather than left empty.
            if n == 1 && s.tabs.iter().all(|t| t.url.starts_with("brume:")) && s.folders.is_empty() && spaces.is_empty() {
                s.workspaces[0].name = name.clone();
                s.workspaces[0].icon = icon(0).into();
                s.workspaces[0].id
            } else {
                s.add_workspace(&name, icon(n), 0)
            }
        });
        if known.is_none() && x["containerTabId"].as_u64().unwrap_or(0) > 0 {
            s.ws_mut(id).unwrap().profile = Some(NSUUID::new().UUIDString().to_string());
        }
        spaces.insert(text(&x["uuid"]), id);
    }
    let home = s.ws;
    let mut folders: HashMap<String, Id> = HashMap::new();
    for x in list("folders") {
        if x["splitViewGroup"] == true {
            continue;
        }
        let (name, ws) = (text(&x["name"]), spaces.get(&text(&x["workspaceId"])).copied().unwrap_or(home));
        let id = s.folders.iter().find(|f| f.name == name && f.ws == ws).map(|f| f.id).unwrap_or_else(|| {
            let id = s.new_id();
            s.folders.push(Folder { id, name, ws, open: x["collapsed"] != true });
            id
        });
        folders.insert(text(&x["id"]), id);
    }
    let mut added = vec![];
    for x in list("tabs") {
        if x["zenIsEmpty"] == true || x["zenIsGlance"] == true {
            continue;
        }
        let e = x["entries"].as_array().and_then(|v| v.get((x["index"].as_u64().unwrap_or(1).max(1) - 1) as usize).or(v.last())).cloned().unwrap_or_default();
        let web = |v: &Value| Some(text(v)).filter(|u| u.starts_with("http://") || u.starts_with("https://"));
        let first = web(&x["_zenPinnedInitialState"]["entry"]["url"]);
        let now = web(&e["url"]);
        let Some(url) = now.clone().or(first.clone()) else { continue };
        let section = if x["zenEssential"] == true { Section::Essential } else if x["pinned"] == true { Section::Pinned } else { Section::Normal };
        let ws = spaces.get(&text(&x["zenWorkspace"])).copied().unwrap_or(home);
        let home = if section == Section::Normal { None } else { first.or(Some(url.clone())) };
        // A pinned tab may have moved on since the last import, but its home stays the same.
        if s.tabs.iter().any(|t| t.section == section && (section == Section::Essential || t.ws == ws) && if home.is_some() { t.home == home } else { t.url == url }) {
            continue;
        }
        let id = s.new_id();
        let title = if now.is_some() { text(&e["title"]) } else { text(&x["_zenPinnedInitialState"]["entry"]["title"]) };
        let folder = folders.get(&text(&x["groupId"])).copied().filter(|_| section == Section::Pinned);
        added.push(url.clone());
        s.tabs.push(Tab { id, url, title, custom_title: Some(text(&x["zenStaticLabel"])).filter(|t| !t.is_empty()), section, ws, folder, home, used: 0 });
    }
    added
}

/// Copies the settings the two browsers share. Returns how many were found in Zen.
pub fn settings(profile: &Path, to: &mut Settings) -> usize {
    let prefs = std::fs::read_to_string(profile.join("prefs.js")).unwrap_or_default();
    let mods = std::fs::read_to_string(profile.join("zen-themes.json")).unwrap_or_default();
    let look = std::fs::read_to_string(profile.join("xulstore.json")).unwrap_or_default();
    apply(&prefs, &mods, &look, to)
}

fn apply(prefs: &str, mods: &str, look: &str, to: &mut Settings) -> usize {
    let p: HashMap<&str, Value> = prefs
        .lines()
        .filter_map(|l| l.strip_prefix("user_pref(\"")?.strip_suffix(");")?.split_once("\", "))
        .filter_map(|(k, v)| Some((k, serde_json::from_str(v).ok()?)))
        .collect();
    let mut n = 0;
    let mut flag = |k: &str, f: &mut dyn FnMut(bool)| {
        if let Some(b) = p.get(k).and_then(|v| v.as_bool()) {
            f(b);
            n += 1;
        }
    };
    flag("zen.view.use-single-toolbar", &mut |b| to.top_bar = !b);
    flag("zen.view.compact.enable-at-startup", &mut |b| to.compact = b);
    flag("zen.tabs.vertical.right-side", &mut |b| to.tabs = b as u8);
    flag("zen.view.sidebar-expanded", &mut |b| to.icons_only = !b);
    flag("zen.tabs.show-newtab-vertical", &mut |b| to.new_tab_button = b);
    flag("browser.ctrlTab.sortByRecentlyUsed", &mut |b| to.recent_tabs = b);
    flag("privacy.donottrackheader.enabled", &mut |b| to.no_track = b);
    if let Some(v) = p.get("layout.css.prefers-color-scheme.content-override").and_then(|v| v.as_u64()) {
        to.look = match v { 0 => 2, 1 => 1, _ => 0 };
        n += 1;
    }
    if let Some(v) = p.get("zen.theme.content-element-separation").and_then(|v| v.as_f64()) {
        to.margin = v.clamp(0.0, 24.0);
        n += 1;
    }
    let mods: Value = serde_json::from_str(mods).unwrap_or_default();
    if mods.as_object().is_some_and(|m| m.values().any(|m| m["name"] == "Left close button" && m["enabled"] != false)) {
        to.close_left = true;
        n += 1;
    }
    let look: Value = serde_json::from_str(look).unwrap_or_default();
    if let Some(w) = look["chrome://browser/content/browser.xhtml"]["navigator-toolbox"]["width"].as_str().and_then(|w| w.trim_end_matches("px").parse::<f64>().ok()) {
        to.sidebar_width = w.clamp(180.0, 420.0);
        n += 1;
    }
    n
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn unpacks_and_rejects_damage() {
        // "abcabcabcabc!" : 3 literals, a 9-byte overlapping copy, 1 literal.
        let mut b = b"mozLz40\0\x0d\0\0\0".to_vec();
        b.extend([0x35, b'a', b'b', b'c', 3, 0, 0x10, b'!']);
        assert_eq!(unpack(&b).unwrap(), b"abcabcabcabc!");
        for n in 0..b.len() {
            assert!(unpack(&b[..n]).is_none(), "{n}");
        }
        b[16] = 9;
        assert!(unpack(&b).is_none());
    }

    #[test]
    fn lists_extensions() {
        let v = serde_json::json!({"addons": [
            {"type": "extension", "location": "app-profile", "id": "a@b", "path": "/else/where/a@b.xpi", "active": false, "defaultLocale": {"name": "A"}},
            {"type": "extension", "location": "app-builtin-addons", "id": "c", "path": "/c.xpi"},
            {"type": "theme", "location": "app-profile", "id": "d", "path": "/d.xpi"},
            {"type": "extension", "location": "app-profile", "id": "e", "path": null}]});
        assert_eq!(addons(&v, Path::new("/p")), [Addon { id: "a@b".into(), name: "A".into(), file: "/p/a@b.xpi".into(), enabled: false }]);
        assert!(addons(&Value::Null, Path::new("/p")).is_empty());
    }
    #[test]
    fn merges_once() {
        let e = |u: &str| json!([{ "url": u, "title": "T" }]);
        let j = json!({
            "spaces": [{"uuid": "a", "name": "Perso", "containerTabId": 0}, {"uuid": "b", "name": "Work", "containerTabId": 2}],
            "folders": [{"id": "f", "name": "News", "workspaceId": "b", "collapsed": true}],
            "tabs": [
                {"entries": e("about:blank"), "index": 1, "pinned": true, "zenEssential": true, "_zenPinnedInitialState": {"entry": {"url": "https://mail.example/", "title": "Mail"}}},
                {"entries": e("https://n.example/x"), "index": 1, "pinned": true, "groupId": "f", "zenWorkspace": "b", "_zenPinnedInitialState": {"entry": {"url": "https://n.example/"}}},
                {"entries": e("https://a.example/"), "index": 7, "zenWorkspace": "a"},
                {"entries": e("about:config"), "zenWorkspace": "a"},
                {"entries": e("javascript:alert(1)"), "zenWorkspace": "a"},
                {"entries": e("https://gone.example"), "zenIsEmpty": true},
            ]
        });
        let icons = [("Home", "house"), ("Work", "case")];
        let mut s = Session::default();
        assert_eq!(merge(&mut s, &j, &icons), ["https://mail.example/", "https://n.example/x", "https://a.example/"]);
        assert_eq!(s.workspaces.iter().map(|w| (w.name.as_str(), w.icon.as_str(), w.profile.is_some())).collect::<Vec<_>>(), [("Perso", "house", false), ("Work", "case", true)]);
        assert_eq!((s.tabs[0].section, s.tabs[0].title.as_str()), (Section::Essential, "Mail"));
        assert_eq!((s.tabs[1].folder, s.tabs[1].home.as_deref()), (Some(s.folders[0].id), Some("https://n.example/")));
        assert!(!s.folders[0].open);
        assert!(merge(&mut s, &j, &icons).is_empty());
        assert_eq!((s.workspaces.len(), s.folders.len(), s.tabs.len()), (2, 1, 3));
        let s = s.sanitize();
        assert_eq!((s.tabs.len(), s.tabs[1].folder), (3, Some(s.folders[0].id)));
    }

    #[test]
    fn reads_settings() {
        let mut s = Settings::default();
        let n = apply(
            "// x\nuser_pref(\"zen.view.use-single-toolbar\", false);\nuser_pref(\"zen.tabs.show-newtab-vertical\", false);\nuser_pref(\"layout.css.prefers-color-scheme.content-override\", 0);\nuser_pref(\"a\", \"b\");\nbroken",
            r#"{"x":{"name":"Left close button","enabled":true}}"#,
            r#"{"chrome://browser/content/browser.xhtml":{"navigator-toolbox":{"width":"230px"}}}"#,
            &mut s,
        );
        assert_eq!((n, s.top_bar, s.new_tab_button, s.look, s.close_left, s.sidebar_width), (5, true, false, 2, true, 230.0));
        assert!(!s.recent_tabs && !s.compact && !s.icons_only);
        assert_eq!(apply("", "", "", &mut s), 0);
    }
}
