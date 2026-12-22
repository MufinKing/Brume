//! Converts ad-block filter lists (EasyList syntax) to WebKit's content-blocker JSON.
//! WebKit then does the blocking in its own process, with no script running in pages.
use serde_json::{Value, json};

/// Used until the full lists are fetched from the settings page.
pub const BUILTIN: &str = include_str!("../assets/trackers.txt");
pub const LISTS: [&str; 2] = ["https://easylist.to/easylist/easylist.txt", "https://easylist.to/easylist/easyprivacy.txt"];
/// WebKit refuses lists above 150 000 rules.
const MAX_RULES: usize = 140_000;

fn escape(s: &str) -> String {
    let mut o = String::new();
    for c in s.chars() {
        if ".+?()[]{}|\\$^*".contains(c) {
            o.push('\\');
        }
        o.push(c);
    }
    o
}

/// WebKit accepts a small ASCII regex subset; alternation is not in it.
fn pattern(p: &str) -> Option<String> {
    if !p.is_ascii() || (p.len() > 1 && p.starts_with('/') && p.ends_with('/')) {
        return None;
    }
    let (mut o, mut p) = (String::new(), p);
    if let Some(r) = p.strip_prefix("||") {
        o.push_str("^[^:]+:(//)?([^/]+\\.)?");
        p = r;
    } else if let Some(r) = p.strip_prefix('|') {
        o.push('^');
        p = r;
    }
    let end = p.ends_with('|');
    let p = p.trim_end_matches('|').trim_matches('*');
    if p.len() < 3 {
        return None;
    }
    for c in p.chars() {
        match c {
            '*' => o.push_str(".*"),
            '^' => o.push_str("[^a-zA-Z0-9_.%-]"),
            c => o.push_str(&escape(&c.to_string())),
        }
    }
    if end {
        o.push('$');
    }
    Some(o)
}

fn domains(list: &str, sep: char) -> Option<(Vec<String>, Vec<String>)> {
    let (mut yes, mut no) = (vec![], vec![]);
    for d in list.split(sep).filter(|d| !d.is_empty()) {
        // Wildcard and non-ASCII domains are not expressible.
        if !d.is_ascii() || d.contains('*') || d.contains('/') {
            return None;
        }
        match d.strip_prefix('~') {
            Some(d) => no.push(format!("*{}", d.to_lowercase())),
            None => yes.push(format!("*{}", d.to_lowercase())),
        }
    }
    Some((yes, no))
}

fn network(line: &str) -> Option<(Value, bool)> {
    let (allow, line) = match line.strip_prefix("@@") {
        Some(l) => (true, l),
        None => (false, line),
    };
    let (pat, opts) = match line.rsplit_once('$') {
        Some((p, o)) if !o.contains('/') => (p, o),
        _ => (line, ""),
    };
    let mut trig = serde_json::Map::new();
    trig.insert("url-filter".into(), pattern(pat)?.into());
    let mut types: Vec<&str> = vec![];
    for o in opts.split(',').filter(|o| !o.is_empty()) {
        match o {
            "script" => types.push("script"),
            "image" => types.push("image"),
            "stylesheet" => types.push("style-sheet"),
            "font" => types.push("font"),
            "media" => types.push("media"),
            "xmlhttprequest" | "websocket" | "ping" | "other" => {
                if !types.contains(&"raw") {
                    types.push("raw")
                }
            }
            "subdocument" => types.push("document"),
            "third-party" | "3p" => {
                trig.insert("load-type".into(), json!(["third-party"]));
            }
            "~third-party" | "1p" => {
                trig.insert("load-type".into(), json!(["first-party"]));
            }
            "match-case" => {
                trig.insert("url-filter-is-case-sensitive".into(), true.into());
            }
            o if o.starts_with("domain=") => {
                let (yes, no) = domains(&o[7..], '|')?;
                // WebKit takes one or the other, not both.
                if !yes.is_empty() {
                    trig.insert("if-domain".into(), yes.into());
                } else {
                    trig.insert("unless-domain".into(), no.into());
                }
            }
            // An option we cannot honour would make the rule too broad: drop the rule.
            _ => return None,
        }
    }
    // "document" would also match the page itself, so iframes are limited to third parties.
    if types.contains(&"document") {
        trig.insert("load-type".into(), json!(["third-party"]));
    }
    if types.is_empty() && !allow {
        types = vec!["script", "image", "style-sheet", "font", "media", "raw", "popup"];
    }
    if !types.is_empty() {
        trig.insert("resource-type".into(), types.into());
    }
    let act = if allow { "ignore-previous-rules" } else { "block" };
    Some((json!({"trigger": trig, "action": {"type": act}}), allow))
}

fn cosmetic(line: &str) -> Option<(Vec<String>, Vec<String>, &str)> {
    let (d, sel) = line.split_once("##")?;
    // Extended selectors and script snippets need code injection; skip them.
    if sel.is_empty() || !sel.is_ascii() || sel.starts_with('+') || sel.starts_with('^') || sel.contains(":-abp") || sel.contains(":has-text") || sel.contains(":style(") {
        return None;
    }
    let (yes, no) = domains(d, ',')?;
    Some((yes, no, sel))
}

pub fn convert(lists: &[&str]) -> String {
    // Rules become text at once: kept as JSON trees, the full lists leave 90 MB of holes in the heap.
    let (mut block, mut allow, mut hide, mut generic) = (Vec::<String>::new(), Vec::<String>::new(), Vec::<String>::new(), vec![]);
    for line in lists.iter().flat_map(|l| l.lines()).map(str::trim) {
        if line.is_empty() || line.starts_with(['!', '[']) || line.contains("#@#") || line.contains("#?#") || line.contains("#$#") {
            continue;
        }
        if line.contains("##") {
            if let Some((yes, no, sel)) = cosmetic(line) {
                if yes.is_empty() && no.is_empty() {
                    generic.push(sel);
                } else {
                    let mut t = json!({"url-filter": ".*"});
                    if yes.is_empty() {
                        t["unless-domain"] = no.into();
                    } else {
                        t["if-domain"] = yes.into();
                    }
                    hide.push(json!({"trigger": t, "action": {"type": "css-display-none", "selector": sel}}).to_string());
                }
            }
        } else if let Some((v, a)) = network(line) {
            if a { allow.push(v.to_string()) } else { block.push(v.to_string()) }
        }
    }
    // One bad selector disables its whole rule, so generic ones are grouped in small batches.
    let mut out: Vec<String> = generic.chunks(20).map(|c| json!({"trigger": {"url-filter": ".*"}, "action": {"type": "css-display-none", "selector": c.join(", ")}}).to_string()).collect();
    out.append(&mut hide);
    out.append(&mut block);
    // Exceptions only affect rules before them, so they go last and always fit.
    out.truncate(MAX_RULES.saturating_sub(allow.len()));
    out.append(&mut allow);
    format!("[{}]", out.join(","))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn one(l: &str) -> Option<Value> {
        serde_json::from_str::<Vec<Value>>(&convert(&[l])).unwrap().pop()
    }

    #[test]
    fn network_rules() {
        let r = one("||ads.example.com^$script,third-party").unwrap();
        assert_eq!(r["trigger"]["url-filter"], "^[^:]+:(//)?([^/]+\\.)?ads\\.example\\.com[^a-zA-Z0-9_.%-]");
        assert_eq!(r["trigger"]["resource-type"], json!(["script"]));
        assert_eq!(r["trigger"]["load-type"], json!(["third-party"]));
        assert_eq!(one("@@||good.com^").unwrap()["action"]["type"], "ignore-previous-rules");
        assert_eq!(one("/banner/*$domain=a.com|b.com").unwrap()["trigger"]["if-domain"], json!(["*a.com", "*b.com"]));
        for bad in ["||x.com^$redirect=noop", "/ad[0-9]+/", "! comment", "[Adblock]", "ab", "||pubé.com^"] {
            assert!(one(bad).is_none(), "{bad}");
        }
    }

    #[test]
    fn cosmetic_rules_and_order() {
        assert_eq!(one("a.com##.ad").unwrap()["trigger"]["if-domain"], json!(["*a.com"]));
        assert_eq!(one("##.ad").unwrap()["action"]["selector"], ".ad");
        assert!(one("a.com##+js(x)").is_none());
        let v: Vec<Value> = serde_json::from_str(&convert(&["@@||ok.com^\n||bad.com^"])).unwrap();
        assert_eq!(v[1]["action"]["type"], "ignore-previous-rules");
    }

    #[test]
    fn builtin_list_is_all_usable() {
        let n = BUILTIN.lines().filter(|l| !l.is_empty() && !l.starts_with('!')).count();
        let v: Vec<Value> = serde_json::from_str(&convert(&[BUILTIN])).unwrap();
        assert!(n > 80 && v.len() == n, "{n} {}", v.len());
    }
}
