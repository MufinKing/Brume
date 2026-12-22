//! Files on disk: settings, session, history and bookmarks.
use crate::address;
use rusqlite::{Connection, params};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::path::{Path, PathBuf};

/// `~/Library/Application Support/Brume`, or `BRUME_DATA` to try things on a separate profile.
pub fn dir() -> PathBuf {
    let d = std::env::var_os("BRUME_DATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join("Library/Application Support/Brume"));
    let _ = std::fs::create_dir_all(&d);
    d
}

/// Reads JSON. A damaged file is set aside, never overwritten, and the copy from the last good start is used.
pub fn load<T: DeserializeOwned>(name: &str) -> Option<T> {
    load_from(&dir(), name)
}
fn load_from<T: DeserializeOwned>(dir: &Path, name: &str) -> Option<T> {
    let (p, bak) = (dir.join(name), dir.join(format!("{name}.bak")));
    let read = |p: &Path| std::fs::read(p).map_err(|e| e.to_string()).and_then(|b| serde_json::from_slice(&b).map_err(|e| e.to_string()));
    if !p.exists() {
        return None;
    }
    match read(&p) {
        Ok(v) => {
            let _ = std::fs::copy(&p, &bak);
            Some(v)
        }
        Err(e) => {
            eprintln!("{name}: {e}; kept as {name}.damaged");
            let _ = std::fs::rename(&p, dir.join(format!("{name}.damaged")));
            read(&bak).ok()
        }
    }
}

pub fn save<T: Serialize>(name: &str, v: &T) {
    let write = || -> std::io::Result<()> {
        let new = serde_json::to_vec(v)?;
        // A page that keeps changing its title would otherwise rewrite the session every few seconds.
        if std::fs::read(dir().join(name)).is_ok_and(|old| old == new) {
            return Ok(());
        }
        let tmp = dir().join(format!("{name}.tmp"));
        std::fs::write(&tmp, new)?;
        std::fs::rename(tmp, dir().join(name))
    };
    if let Err(e) = write() {
        eprintln!("could not save {name}: {e}");
    }
}

#[derive(Serialize, Deserialize, Clone)]
#[serde(default)]
pub struct Settings {
    pub engine: usize,
    /// Minutes before an unused tab sleeps. 0 turns it off.
    pub sleep_minutes: u64,
    pub block_ads: bool,
    pub ad_exceptions: Vec<String>,
    pub sidebar_width: f64,
    /// Tabs hide until the pointer reaches the edge they are on.
    pub compact: bool,
    /// What compact mode hides when there is a toolbar: 0 the tabs, 1 the toolbar, 2 both.
    pub compact_hide: u8,
    /// Where tabs are: 0 left, 1 right, 2 on top.
    pub tabs: u8,
    /// A narrow sidebar that shows only icons.
    pub icons_only: bool,
    /// Space around the page, in points.
    pub margin: f64,
    /// Radius of the page's corners, in points.
    pub corners: f64,
    /// Height of a tab in the sidebar, in points.
    pub row: f64,
    /// Strength of the workspace's colour, as a share of the usual one.
    pub tint: f64,
    /// Address, buttons and extensions in a bar above the page instead of in the sidebar.
    pub top_bar: bool,
    /// Off moves the extensions into the site options menu.
    pub ext_icons: bool,
    pub new_tab_button: bool,
    pub close_left: bool,
    /// Ctrl-Tab goes through tabs by last use instead of top to bottom.
    pub recent_tabs: bool,
    /// Animate even when macOS asks apps to reduce motion.
    pub motion: bool,
    /// 0 follows macOS, 1 light, 2 dark.
    pub look: usize,
    /// Sends Global Privacy Control, the successor of Do Not Track.
    pub no_track: bool,
    /// Offer Apple Passwords under sign-in fields.
    pub offer_passwords: bool,
    /// Experimental: sign in with a passkey kept on a phone, by QR code.
    pub passkeys: bool,
    /// Sends what is typed to the search engine. Off unless asked for.
    pub suggest: bool,
    /// Page zoom by host, where it is not 100%.
    pub zooms: std::collections::BTreeMap<String, f64>,
    /// Sites whose cookies a cleanup never touches.
    pub keep_cookies: Vec<String>,
    /// Visits from which a site counts as often used, and keeps its cookies.
    pub cookie_visits: i64,
    pub filters_updated: u64,
    /// Look for new versions of Brume once a day.
    pub updates: bool,
    /// The version the user answered "Later" to.
    pub update_later: String,
}

impl Settings {
    /// Whether the address has a bar of its own. Neither tabs on top nor a narrow sidebar have room for it.
    pub fn bar(&self) -> bool {
        self.top_bar || self.tabs == 2 || self.icons_only
    }
    pub fn narrow(&self) -> bool {
        self.icons_only && self.tabs != 2
    }
}
impl Default for Settings {
    fn default() -> Self {
        Settings { engine: 0, sleep_minutes: 10, block_ads: true, ad_exceptions: vec![], sidebar_width: 240.0, compact: false, compact_hide: 0, tabs: 0, icons_only: false, margin: 8.0, corners: 10.0, row: 36.0, tint: 1.0, top_bar: false, ext_icons: true, new_tab_button: true, close_left: false, recent_tabs: false, motion: false, look: 0, no_track: true, offer_passwords: true, passkeys: false, suggest: false, zooms: Default::default(), keep_cookies: vec![], cookie_visits: 10, filters_updated: 0, updates: true, update_later: String::new() }
    }
}

#[derive(Serialize, Debug, Clone, PartialEq)]
pub struct Entry {
    pub url: String,
    pub title: String,
    pub time: i64,
    pub bookmarked: bool,
}

pub struct Store(Connection);

pub fn now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

impl Store {
    pub fn open(p: &Path) -> rusqlite::Result<Store> {
        let c = Connection::open(p)?;
        c.execute_batch(
            "PRAGMA journal_mode=WAL; PRAGMA synchronous=NORMAL; PRAGMA cache_size=-512;
             CREATE TABLE IF NOT EXISTS history(url TEXT PRIMARY KEY, title TEXT NOT NULL DEFAULT '', visits INTEGER NOT NULL DEFAULT 0, last INTEGER NOT NULL);
             CREATE INDEX IF NOT EXISTS history_last ON history(last);
             CREATE TABLE IF NOT EXISTS bookmarks(url TEXT PRIMARY KEY, title TEXT NOT NULL DEFAULT '', added INTEGER NOT NULL);",
        )?;
        Ok(Store(c))
    }

    fn run(&self, sql: &str, p: impl rusqlite::Params) -> usize {
        self.0.execute(sql, p).unwrap_or_else(|e| {
            eprintln!("database: {e}");
            0
        })
    }

    pub fn visit(&self, url: &str, title: &str) {
        self.run(
            "INSERT INTO history VALUES(?1,?2,1,?3) ON CONFLICT(url) DO UPDATE SET visits=visits+1, last=?3, title=CASE WHEN ?2='' THEN title ELSE ?2 END",
            params![url, title, now()],
        );
    }
    pub fn retitle(&self, url: &str, title: &str) {
        self.run("UPDATE history SET title=?2 WHERE url=?1", params![url, title]);
    }
    pub fn forget(&self, url: &str) {
        self.run("DELETE FROM history WHERE url=?1", params![url]);
    }
    /// Deletes pages last visited from `from` up to, but not at, `to`. Returns how many.
    pub fn clear_history(&self, from: i64, to: i64) -> usize {
        self.run("DELETE FROM history WHERE last>=?1 AND last<?2", params![from, to])
    }
    pub fn count_history(&self, from: i64, to: i64) -> i64 {
        self.0.query_row("SELECT COUNT(*) FROM history WHERE last>=?1 AND last<?2", params![from, to], |r| r.get(0)).unwrap_or(0)
    }
    /// Every page in the history and how often it was visited.
    pub fn visits(&self) -> Vec<(String, i64)> {
        let q = || self.0.prepare("SELECT url,visits FROM history")?.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<rusqlite::Result<_>>();
        q().unwrap_or_else(|e| {
            eprintln!("database: {e}");
            vec![]
        })
    }
    pub fn is_bookmarked(&self, url: &str) -> bool {
        self.0.query_row("SELECT 1 FROM bookmarks WHERE url=?1", [url], |_| Ok(())).is_ok()
    }
    pub fn bookmark(&self, url: &str, title: &str, on: bool) {
        if on {
            self.run("INSERT OR REPLACE INTO bookmarks VALUES(?1,?2,?3)", params![url, title, now()]);
        } else {
            self.run("DELETE FROM bookmarks WHERE url=?1", params![url]);
        }
    }

    fn rows(&self, sql: &str, p: impl rusqlite::Params) -> Vec<Entry> {
        let q = || -> rusqlite::Result<Vec<Entry>> {
            self.0
                .prepare_cached(sql)?
                .query_map(p, |r| Ok(Entry { url: r.get(0)?, title: r.get(1)?, time: r.get(2)?, bookmarked: r.get(3)? }))?
                .collect()
        };
        q().unwrap_or_else(|e| {
            eprintln!("database: {e}");
            vec![]
        })
    }

    fn like(q: &str) -> String {
        format!("%{}%", q.replace('\\', "\\\\").replace('%', "\\%").replace('_', "\\_"))
    }

    pub fn history(&self, q: &str, limit: usize) -> Vec<Entry> {
        self.rows(
            "SELECT url,title,last,0 FROM history WHERE url LIKE ?1 ESCAPE '\\' OR title LIKE ?1 ESCAPE '\\' ORDER BY last DESC LIMIT ?2",
            params![Self::like(q), limit as i64],
        )
    }
    pub fn bookmarks(&self, q: &str) -> Vec<Entry> {
        self.rows(
            "SELECT url,title,added,1 FROM bookmarks WHERE url LIKE ?1 ESCAPE '\\' OR title LIKE ?1 ESCAPE '\\' ORDER BY added DESC, title",
            params![Self::like(q)],
        )
    }

    /// Address bar suggestions: bookmarks and often visited pages first, host matches above the rest.
    pub fn suggest(&self, q: &str, limit: usize) -> Vec<Entry> {
        let q = q.trim();
        let mut v = self.rows(
            "SELECT url,title,t,b FROM (
               SELECT url,title,last AS t,visits AS n,0 AS b FROM history WHERE (url LIKE ?1 ESCAPE '\\' OR title LIKE ?1 ESCAPE '\\') AND url NOT IN (SELECT url FROM bookmarks)
               UNION ALL SELECT b.url,b.title,b.added,COALESCE(h.visits,0)+20,1 FROM bookmarks b LEFT JOIN history h ON h.url=b.url
                 WHERE b.url LIKE ?1 ESCAPE '\\' OR b.title LIKE ?1 ESCAPE '\\')
             ORDER BY n DESC, t DESC LIMIT 60",
            params![Self::like(q)],
        );
        let low = q.to_lowercase();
        v.sort_by_key(|e| {
            let h = address::host(&e.url);
            !h.strip_prefix("www.").unwrap_or(h).starts_with(&low)
        });
        v.truncate(limit);
        v
    }

    /// Copies bookmarks and history from a Firefox-family `places.sqlite` (Zen uses that format).
    pub fn import_places(&self, src: &Path) -> Result<(usize, usize), String> {
        on_copy(src, |db| {
            let e = |e: rusqlite::Error| e.to_string();
            self.0.execute("ATTACH ?1 AS src", [db.to_string_lossy()]).map_err(e)?;
            let r = (|| {
                let b = self.0.execute(
                    "INSERT OR IGNORE INTO bookmarks SELECT p.url, COALESCE(b.title,p.title,''), COALESCE(b.dateAdded,0)/1000000
                     FROM src.moz_bookmarks b JOIN src.moz_places p ON p.id=b.fk WHERE b.type=1 AND p.url LIKE 'http%'", [])?;
                let h = self.0.execute(
                    "INSERT OR IGNORE INTO history SELECT url, COALESCE(title,''), visit_count, last_visit_date/1000000
                     FROM src.moz_places WHERE visit_count>0 AND hidden=0 AND last_visit_date IS NOT NULL AND url LIKE 'http%'", [])?;
                Ok((b, h))
            })().map_err(e);
            self.0.execute("DETACH src", []).map_err(e)?;
            r
        })
    }
}

/// Runs `f` on a copy of another browser's database, because the original is locked while that browser runs.
fn on_copy<T>(src: &Path, f: impl FnOnce(&Path) -> Result<T, String>) -> Result<T, String> {
    static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let tmp = std::env::temp_dir().join(format!("brume-import-{}-{}", std::process::id(), N.fetch_add(1, std::sync::atomic::Ordering::Relaxed)));
    std::fs::create_dir_all(&tmp).map_err(|e| e.to_string())?;
    let db = tmp.join("copy.sqlite");
    let work = || {
        std::fs::copy(src, &db).map_err(|e| e.to_string())?;
        let wal = PathBuf::from(format!("{}-wal", src.display()));
        if wal.exists() {
            std::fs::copy(wal, tmp.join("copy.sqlite-wal")).map_err(|e| e.to_string())?;
        }
        // Open it once on its own so its journal is merged before it is used.
        Connection::open(&db).and_then(|c| c.execute_batch("PRAGMA journal_mode=DELETE;")).map_err(|e| e.to_string())?;
        f(&db)
    };
    let r = work();
    let _ = std::fs::remove_dir_all(&tmp);
    r
}

/// Site icons kept by a Firefox-family browser for these hosts, best size first.
pub fn zen_icons(profile: &Path, hosts: &[String]) -> Vec<(String, Vec<u8>)> {
    let read = |db: &Path| {
        let c = Connection::open(db)?;
        let mut q = c.prepare(
            "SELECT i.data FROM moz_pages_w_icons p JOIN moz_icons_to_pages t ON t.page_id=p.id JOIN moz_icons i ON i.id=t.icon_id
             WHERE (p.page_url LIKE 'https://'||?1||'/%' OR p.page_url LIKE 'http://'||?1||'/%') AND length(i.data)<1000000
             ORDER BY i.width<32, i.width LIMIT 1")?;
        Ok(hosts.iter().filter_map(|h| Some((h.clone(), q.query_row([h], |r| r.get(0)).ok()?))).collect())
    };
    on_copy(&profile.join("favicons.sqlite"), |db| read(db).map_err(|e: rusqlite::Error| e.to_string())).unwrap_or_else(|e| {
        eprintln!("site icons: {e}");
        vec![]
    })
}

/// Newest Zen profile that has a history database.
pub fn zen_places() -> Option<PathBuf> {
    let root = PathBuf::from(std::env::var_os("HOME")?).join("Library/Application Support/zen/Profiles");
    std::fs::read_dir(root)
        .ok()?
        .filter_map(|e| Some(e.ok()?.path().join("places.sqlite")))
        .filter_map(|p| Some((std::fs::metadata(&p).ok()?.modified().ok()?, p)))
        .max()
        .map(|x| x.1)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn mem() -> Store {
        Store::open(Path::new(":memory:")).unwrap()
    }

    #[test]
    fn history_and_suggestions() {
        let s = mem();
        for _ in 0..5 {
            s.visit("https://other.org/git", "Git things");
        }
        s.visit("https://github.com/", "");
        s.visit("https://github.com/", "GitHub");
        s.visit("https://x.com/100%_a", "pct");
        assert_eq!(s.suggest("git", 5)[0].url, "https://github.com/");
        assert_eq!(s.suggest("git", 5)[0].title, "GitHub");
        assert_eq!(s.history("100%_", 9).len(), 1);
        assert_eq!(s.history("1000", 9).len(), 0);
        s.bookmark("https://github.com/", "GH", true);
        let g: Vec<_> = s.suggest("github", 9);
        assert_eq!((g.len(), g[0].bookmarked), (1, true));
        s.bookmark("https://github.com/", "", false);
        assert!(!s.is_bookmarked("https://github.com/"));
        s.clear_history(0, i64::MAX);
        assert!(s.history("", 9).is_empty());
    }

    #[test]
    fn clears_a_period() {
        let s = mem();
        for t in [100, 200, 300] {
            s.run("INSERT INTO history VALUES(?1,'',2,?2)", params![format!("https://{t}"), t]);
        }
        assert_eq!((s.count_history(200, 300), s.clear_history(200, 300)), (1, 1));
        assert_eq!(s.visits().len(), 2);
        assert_eq!((s.clear_history(300, i64::MAX), s.clear_history(0, 100), s.history("", 9).len()), (1, 0, 1));
    }

    #[test]
    fn damaged_files_fall_back_to_the_last_good_copy() {
        let d = std::env::temp_dir().join(format!("brume-load-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        assert_eq!(load_from::<Vec<u8>>(&d, "x"), None);
        std::fs::write(d.join("x"), "[1,2]").unwrap();
        assert_eq!(load_from(&d, "x"), Some(vec![1u8, 2]));
        std::fs::write(d.join("x"), b"[1,\xff").unwrap();
        assert_eq!(load_from(&d, "x"), Some(vec![1u8, 2]));
        assert!(d.join("x.damaged").exists());
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn imports_zen_places() {
        let p = std::env::temp_dir().join(format!("brume-test-{}.sqlite", std::process::id()));
        let _ = std::fs::remove_file(&p);
        let c = Connection::open(&p).unwrap();
        c.execute_batch(
            "CREATE TABLE moz_places(id INTEGER PRIMARY KEY,url TEXT,title TEXT,visit_count INT,hidden INT,last_visit_date INT);
             CREATE TABLE moz_bookmarks(id INTEGER PRIMARY KEY,type INT,fk INT,title TEXT,dateAdded INT);
             INSERT INTO moz_places VALUES(1,'https://a.com/','A',3,0,1700000000000000),(2,'https://b.com/',NULL,0,0,NULL),(3,'place:x','q',9,0,1);
             INSERT INTO moz_bookmarks VALUES(1,1,2,'Bee',1700000000000000),(2,2,NULL,'folder',0),(3,1,3,'query',0);",
        ).unwrap();
        // Keep `c` open: importing must work while the other browser is running.
        let s = mem();
        assert_eq!(s.import_places(&p), Ok((1, 1)));
        assert_eq!(s.bookmarks("")[0].title, "Bee");
        assert_eq!(s.history("", 5)[0].time, 1700000000);
        assert_eq!(s.import_places(&p), Ok((0, 0)));
        assert!(s.import_places(Path::new("/nope")).is_err());
        drop(c);
        let _ = std::fs::remove_file(p);
    }
}
