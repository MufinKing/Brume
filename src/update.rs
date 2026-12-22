//! Updates from GitHub releases. Nothing is replaced unless the user agrees and the package carries
//! the signature of the key that belongs to `assets/update.pem`.
use crate::app::app;
use crate::util::*;
use objc2_app_kit::*;
use objc2_foundation::*;
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::process::Command;

const API: &str = "https://api.github.com/repos/MufinKing/Brume/releases/latest";
const FILES: &str = "https://github.com/MufinKing/Brume/releases/download/";
const KEY: &str = include_str!("../assets/update.pem");
const DAY: f64 = 86_400.0;

/// Where releases are listed, and how the addresses of their files must start.
fn source() -> (String, String) {
    #[cfg(feature = "test-hooks")]
    if let Ok(u) = std::env::var("BRUME_UPDATES") {
        return (format!("{u}/latest"), u);
    }
    (API.into(), FILES.into())
}

#[derive(Clone, Debug, PartialEq)]
struct Release {
    version: String,
    notes: String,
    zip: String,
    sig: String,
}

fn number(v: &str) -> Option<[u32; 3]> {
    let p: Vec<u32> = v.split('.').map(|n| n.parse().ok()).collect::<Option<_>>()?;
    p.try_into().ok()
}
fn newer(v: &str, than: &str) -> bool {
    number(v).zip(number(than)).is_some_and(|(a, b)| a > b)
}

fn read(b: &[u8], files: &str) -> Option<Release> {
    let v: Value = serde_json::from_slice(b).ok()?;
    let version = v["tag_name"].as_str()?.trim_start_matches('v').to_string();
    number(&version)?;
    let file = |n: &str| {
        let a = v["assets"].as_array()?.iter().find(|a| a["name"] == n)?;
        a["browser_download_url"].as_str().filter(|u| u.starts_with(files)).map(str::to_string)
    };
    let notes = v["body"].as_str().unwrap_or("").lines().map(|l| l.trim_start_matches('#').trim()).filter(|l| !l.is_empty()).take(10).collect::<Vec<_>>().join("\n");
    Some(Release { notes: notes.chars().take(700).collect(), zip: file("Brume.zip")?, sig: file("Brume.zip.sig")?, version })
}

/// Looks for updates a little after the start and then once a day, unless that is turned off.
pub fn watch() {
    later(20.0, daily);
}
fn daily() {
    if app().settings.borrow().updates {
        check(false, |_| {});
    }
    later(DAY, daily);
}

/// `done` gets a sentence about the outcome. A version the user put off is only offered again when asked.
pub fn check(asked: bool, done: impl Fn(&str) + 'static) {
    let (api, files) = source();
    fetch(&url(&api).unwrap(), 1_000_000, move |b| {
        let Some(r) = b.and_then(|b| read(&b, &files)) else { return done("Could not reach the update page. Try again later.") };
        if !newer(&r.version, env!("CARGO_PKG_VERSION")) {
            return done("You have the latest version.");
        }
        done(&format!("Brume {} is available.", r.version));
        if asked || app().settings.borrow().update_later != r.version {
            offer(r)
        }
    });
}

fn offer(r: Release) {
    let Some(w) = app().front() else { return };
    let body = format!("You have {}. Your tabs come back after the restart.\n\n{}", env!("CARGO_PKG_VERSION"), r.notes);
    ask(&w.ns, &format!("Update to Brume {}?", r.version), body.trim(), &["Update and Restart", "Later"], None, move |i, _| {
        if i == 0 {
            return install(r.clone());
        }
        app().settings.borrow_mut().update_later = r.version.clone();
        app().save_settings();
    });
}

fn say(text: &str) {
    if let Some(w) = app().front() {
        w.toast(text)
    }
}
fn failed(why: &str) {
    if let Some(w) = app().front() {
        ask(&w.ns, "Brume was not updated", why, &["OK"], None, |_, _| {})
    }
}

fn install(r: Release) {
    let me = PathBuf::from(NSBundle::mainBundle().bundlePath().to_string());
    // Run from the disk image, or from the hidden copy macOS makes of an app that was never moved.
    if me.starts_with("/Volumes") || me.components().any(|c| c.as_os_str() == "AppTranslocation") {
        return failed("Move Brume to the Applications folder first, then open it from there.");
    }
    let (Some(zip), Some(sig)) = (url(&r.zip), url(&r.sig)) else { return failed("The download address is not valid.") };
    say("Downloading the update\u{2026}");
    let id = NSBundle::mainBundle().bundleIdentifier().map(|i| i.to_string()).unwrap_or_default();
    fetch(&sig, 10_000, move |sig| {
        let Some(sig) = sig else { return failed("The update could not be downloaded.") };
        let (me, id, version) = (me.clone(), id.clone(), r.version.clone());
        fetch(&zip, 200_000_000, move |zip| {
            let Some(zip) = zip else { return failed("The update could not be downloaded.") };
            let (me, id, version, sig) = (me.clone(), id.clone(), version.clone(), sig.clone());
            std::thread::spawn(move || {
                let r = prepare(&me, &id, &zip, &sig, KEY, &version);
                on_main(move || match &r {
                    Ok(dir) => restart(&me, dir),
                    Err(e) => failed(e),
                })
            });
        });
    });
}

fn run(cmd: &str, args: &[&std::ffi::OsStr]) -> bool {
    Command::new(cmd).args(args).stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).status().is_ok_and(|s| s.success())
}

/// Whether `sig` is the signature of the file at `f` made with the private half of `key`.
fn signed(dir: &Path, f: &Path, sig: &[u8], key: &str) -> bool {
    let (k, s) = (dir.join("key.pem"), dir.join("sig"));
    std::fs::write(&k, key).is_ok()
        && std::fs::write(&s, sig).is_ok()
        && run("/usr/bin/openssl", &["dgst".as_ref(), "-sha256".as_ref(), "-verify".as_ref(), k.as_ref(), "-signature".as_ref(), s.as_ref(), f.as_ref()])
}

/// Checks the package and unpacks it beside the app, so that swapping them is one rename. Returns that folder.
fn prepare(me: &Path, id: &str, zip: &[u8], sig: &[u8], key: &str, version: &str) -> Result<PathBuf, String> {
    let dir = me.parent().ok_or("Brume's folder was not found.")?.join(format!(".brume-update-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir(&dir).map_err(|e| format!("Brume may not write to its folder: {e}"))?;
    let check = || {
        let (z, new) = (dir.join("Brume.zip"), dir.join("Brume.app"));
        std::fs::write(&z, zip).map_err(|e| e.to_string())?;
        if !signed(&dir, &z, sig, key) {
            return Err("The package is not signed by Brume's author, so it was thrown away.".to_string());
        }
        if !run("/usr/bin/ditto", &["-xk".as_ref(), z.as_ref(), dir.as_ref()]) || !run("/usr/bin/codesign", &["--verify".as_ref(), "--deep".as_ref(), "--strict".as_ref(), new.as_ref()]) {
            return Err("The package is damaged.".into());
        }
        let info = |k: &str| Command::new("/usr/bin/plutil").args(["-extract", k, "raw", "-o", "-"]).arg(new.join("Contents/Info.plist")).output().map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string()).unwrap_or_default();
        // An old package has a good signature too, and must not pass for a new one.
        if info("CFBundleShortVersionString") != version || info("CFBundleIdentifier") != id {
            return Err("The package is not the version it claims to be.".into());
        }
        // Everything Brume saves is marked as downloaded. This was just checked against Brume's own key.
        run("/usr/bin/xattr", &["-dr".as_ref(), "com.apple.quarantine".as_ref(), new.as_ref()]);
        Ok(())
    };
    match check() {
        Ok(()) => Ok(dir),
        Err(e) => {
            let _ = std::fs::remove_dir_all(&dir);
            Err(e)
        }
    }
}

/// Swaps the apps once this one has quit, puts the old one back if that fails, and opens the result.
/// If the user decides not to quit, nothing happens after a minute.
const SWAP: &str = r#"i=0
while kill -0 "$1" 2>/dev/null; do i=$((i+1)); [ $i -gt 300 ] && { rm -rf "$3"; exit 1; }; sleep 0.2; done
mv "$2" "$3/old.app" && { mv "$3/Brume.app" "$2" || mv "$3/old.app" "$2"; }
[ -d "$2" ] && rm -rf "$3"
open "$2""#;

fn restart(me: &Path, dir: &Path) {
    let r = Command::new("/bin/sh").args(["-c", SWAP, "sh"]).arg(std::process::id().to_string()).arg(me).arg(dir).stdin(std::process::Stdio::null()).spawn();
    match r {
        Ok(_) => NSApplication::sharedApplication(mtm()).terminate(None),
        Err(e) => {
            let _ = std::fs::remove_dir_all(dir);
            failed(&e.to_string())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions() {
        assert!(newer("0.4.0", "0.3.9") && newer("0.10.0", "0.9.9") && newer("1.0.0", "0.99.99"));
        assert!(!newer("0.4.0", "0.4.0") && !newer("0.3.9", "0.4.0") && !newer("1.0", "0.4.0") && !newer("1.0.0-beta", "0.4.0"));
    }
    #[test]
    fn releases() {
        let make = |host: &str, tag: &str| format!(r###"{{"tag_name":"{tag}","body":"## New\n\n- One","assets":[{{"name":"Brume.zip","browser_download_url":"{host}v1/Brume.zip"}},{{"name":"Brume.zip.sig","browser_download_url":"{host}v1/Brume.zip.sig"}}]}}"###);
        let r = read(make(FILES, "v1.2.3").as_bytes(), FILES).unwrap();
        assert_eq!((r.version.as_str(), r.notes.as_str()), ("1.2.3", "New\n- One"));
        assert!(read(make("https://evil.com/", "v1.2.3").as_bytes(), FILES).is_none());
        assert!(read(make(FILES, "nightly").as_bytes(), FILES).is_none());
        assert!(read(b"{\"message\":\"Not Found\"}", FILES).is_none());
    }
    #[test]
    fn signatures() {
        let d = std::env::temp_dir().join(format!("brume-sig-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir(&d).unwrap();
        let p = |n: &str| d.join(n).to_string_lossy().to_string();
        let ssl = |a: &[&str]| assert!(Command::new("/usr/bin/openssl").args(a).output().unwrap().status.success());
        std::fs::write(d.join("f"), "hello").unwrap();
        ssl(&["ecparam", "-name", "prime256v1", "-genkey", "-noout", "-out", &p("mine")]);
        ssl(&["ec", "-in", &p("mine"), "-pubout", "-out", &p("pub")]);
        ssl(&["dgst", "-sha256", "-sign", &p("mine"), "-out", &p("s"), &p("f")]);
        let (key, sig) = (std::fs::read_to_string(d.join("pub")).unwrap(), std::fs::read(d.join("s")).unwrap());
        assert!(signed(&d, &d.join("f"), &sig, &key));
        // Another key, a changed file and a missing signature.
        assert!(!signed(&d, &d.join("f"), &sig, KEY));
        assert!(!signed(&d, &d.join("f"), b"", &key));
        std::fs::write(d.join("f"), "hellp").unwrap();
        assert!(!signed(&d, &d.join("f"), &sig, &key));
        std::fs::remove_dir_all(&d).unwrap();
    }
}
