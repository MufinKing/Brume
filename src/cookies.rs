//! Clearing the cookies of sites one rarely uses, while the ones that matter stay signed in.
use crate::address;
use crate::app::app;
use crate::model::Section;
use crate::util::*;
use block2::RcBlock;
use objc2::rc::Retained;
use objc2_foundation::*;
use objc2_web_kit::*;
use serde_json::{Value, json};
use std::cell::{Cell, RefCell};
use std::collections::{BTreeSet, HashMap};
use std::ptr::NonNull;
use std::rc::Rc;

type Found = Vec<(Retained<WKWebsiteDataStore>, Retained<WKWebsiteDataRecord>)>;

/// What signs someone in or remembers them. Leaves out the plain cache, which nobody misses.
fn types() -> Retained<NSSet<NSString>> {
    unsafe {
        NSSet::from_slice(&[
            WKWebsiteDataTypeCookies, WKWebsiteDataTypeLocalStorage, WKWebsiteDataTypeSessionStorage, WKWebsiteDataTypeIndexedDBDatabases,
            WKWebsiteDataTypeServiceWorkerRegistrations, WKWebsiteDataTypeFetchCache, WKWebsiteDataTypeFileSystem,
        ])
    }
}

/// Finds the data of every site, also in the separate stores of workspaces.
fn find(done: impl Fn(Found) + 'static) {
    let done = Rc::new(done);
    let b = RcBlock::new(move |ids: NonNull<NSArray<NSUUID>>| {
        let mut stores = vec![unsafe { WKWebsiteDataStore::defaultDataStore(mtm()) }];
        stores.extend(unsafe { ids.as_ref() }.iter().map(|u| unsafe { WKWebsiteDataStore::dataStoreForIdentifier(&u, mtm()) }));
        let (left, all) = (Rc::new(Cell::new(stores.len())), Rc::new(RefCell::new(Found::new())));
        for s in stores {
            let (left, all, done, s2) = (left.clone(), all.clone(), done.clone(), s.clone());
            let b = RcBlock::new(move |r: NonNull<NSArray<WKWebsiteDataRecord>>| {
                all.borrow_mut().extend(unsafe { r.as_ref() }.iter().map(|r| (s2.clone(), r)));
                left.set(left.get() - 1);
                if left.get() == 0 {
                    done(all.take());
                }
            });
            unsafe { s.fetchDataRecordsOfTypes_completionHandler(&types(), &b) };
        }
    });
    unsafe { WKWebsiteDataStore::fetchAllDataStoreIdentifiers(&b, mtm()) };
}

/// The sites that matter, and how often each was visited.
#[derive(Default)]
struct Known {
    keep: BTreeSet<String>,
    why: HashMap<String, &'static str>,
    visits: HashMap<String, i64>,
    min: i64,
}
impl Known {
    fn now() -> Known {
        let s = app().settings.borrow();
        let mut k = Known { keep: s.keep_cookies.iter().cloned().collect(), min: s.cookie_visits, ..Default::default() };
        // From the weakest reason to the strongest, which replaces it.
        for w in app().wins().iter().filter(|w| !w.private) {
            for t in &w.s.borrow().tabs {
                let pinned = t.section != Section::Normal;
                for u in [Some(&t.url), t.home.as_ref()].into_iter().flatten() {
                    k.note(u, if pinned { "Pinned" } else { "Open in a tab" });
                }
            }
        }
        for e in app().store.bookmarks("") {
            k.note(&e.url, "Bookmarked");
        }
        for (u, n) in app().store.visits() {
            *k.visits.entry(address::site(address::host(&u))).or_default() += n;
        }
        k
    }
    fn note(&mut self, u: &str, why: &'static str) {
        let e = self.why.entry(address::site(address::host(u))).or_insert(why);
        if why != "Open in a tab" {
            *e = why;
        }
    }
    /// Why a site's cookies stay. `None` means they may go.
    fn reason(&self, site: &str) -> Option<&'static str> {
        if self.keep.contains(site) {
            return Some("Always kept");
        }
        self.why.get(site).copied().or((self.visits.get(site).copied().unwrap_or(0) >= self.min).then_some("Visited often"))
    }
}

/// Every site with data, and whether a cleanup would keep it.
pub fn list(done: impl Fn(Value) + 'static) {
    find(move |found| {
        let k = Known::now();
        // Also those always kept that have no data right now, so they can be taken off the list.
        let names: BTreeSet<String> = found.iter().map(|(_, r)| unsafe { r.displayName() }.to_string()).chain(k.keep.iter().cloned()).collect();
        let sites: Vec<Value> = names.iter().map(|n| {
            let site = address::site(n);
            json!({"name": n, "why": k.reason(&site), "always": k.keep.contains(&site), "visits": k.visits.get(&site).copied().unwrap_or(0)})
        }).collect();
        done(json!({"min": k.min, "sites": sites}))
    });
}

/// Clears the named sites. One that has started to matter since the list was shown is left alone.
pub fn clear(names: Vec<String>, done: impl Fn(Value) + 'static) {
    let done = Rc::new(done);
    find(move |found| {
        let k = Known::now();
        let mut stores: Vec<(Retained<WKWebsiteDataStore>, Vec<Retained<WKWebsiteDataRecord>>)> = vec![];
        for (s, r) in found {
            let n = unsafe { r.displayName() }.to_string();
            if !names.contains(&n) || k.reason(&address::site(&n)).is_some() {
                continue;
            }
            match stores.iter_mut().find(|x| x.0 == s) {
                Some(x) => x.1.push(r),
                None => stores.push((s, vec![r])),
            }
        }
        if stores.is_empty() {
            return done(json!({"ok": true}));
        }
        let left = Rc::new(Cell::new(stores.len()));
        for (s, r) in stores {
            let (left, done) = (left.clone(), done.clone());
            let b = RcBlock::new(move || {
                left.set(left.get() - 1);
                if left.get() == 0 {
                    done(json!({"ok": true}));
                }
            });
            unsafe { s.removeDataOfTypes_forDataRecords_completionHandler(&types(), &NSArray::from_retained_slice(&r), &b) };
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_sites_that_matter_stay() {
        let mut k = Known { keep: ["bank.com".to_string()].into(), min: 10, ..Default::default() };
        k.note("https://mail.google.com/x", "Bookmarked");
        k.note("https://www.google.com/", "Open in a tab");
        k.note("https://news.bbc.co.uk/", "Open in a tab");
        k.visits.extend([("often.com".to_string(), 10), ("rare.com".to_string(), 9)]);
        let r = |s| k.reason(s);
        assert_eq!((r("bank.com"), r("google.com"), r("bbc.co.uk")), (Some("Always kept"), Some("Bookmarked"), Some("Open in a tab")));
        assert_eq!((r("often.com"), r("rare.com"), r("tracker.net"), r("co.uk")), (Some("Visited often"), None, None, None));
    }
}
