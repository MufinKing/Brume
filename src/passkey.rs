//! Signing in with a passkey kept on a phone, by QR code. Experimental, and off unless turned on in Settings.
//!
//! The page only says what it wants. Which site is asking comes from WebKit, and this file decides whether that
//! site may have the passkey. A helper process of our own then talks to the phone: a fault in it cannot take
//! the browser down, and ending it ends all Bluetooth and network use.
use crate::app::app;
use crate::model::Id;
use crate::util::*;
use crate::win::Win;
use block2::RcBlock;
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, NSObject};
use objc2::{AnyThread, class, msg_send};
use objc2_app_kit::*;
use objc2_core_foundation::CGSize;
use objc2_foundation::*;
use objc2_web_kit::WKScriptMessage;
use serde_cbor_2::Value as Cbor;
use serde_json::{Value, json};
use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::io::{BufRead, Read, Write};
use std::process::{Child, Command, Stdio};
use std::rc::Rc;
use webauthn_authenticator_rs::cable::connect_cable_authenticator;
use webauthn_authenticator_rs::error::{CtapError, WebauthnCError};
use webauthn_authenticator_rs::transport::Token;
use webauthn_authenticator_rs::types::{CableRequestType, CableState, EnrollSampleStatus};
use webauthn_authenticator_rs::ui::UiCallback;

pub type Reply = RcBlock<dyn Fn(*mut AnyObject, *mut NSString)>;
/// How long the code can be scanned and the phone answer.
const WAIT: f64 = 180.0;

/// What pages see of WebAuthn while this is on. It runs in the page's world, so nothing here is a safeguard:
/// a page that changes it only fools itself.
pub const PAGE: &str = r#"{const H=window.webkit?.messageHandlers?.passkey,C=window.CredentialsContainer?.prototype;
if(top===self&&isSecureContext&&H&&C){
const post=m=>H.postMessage(m),oldGet=C.get,key={},no=(n,m)=>new DOMException(m,n),
enc=b=>{const u=ArrayBuffer.isView(b)?new Uint8Array(b.buffer,b.byteOffset,b.byteLength):new Uint8Array(b);let s='';for(const c of u)s+=String.fromCharCode(c);return btoa(s).replaceAll('+','-').replaceAll('/','_').replaceAll('=','')},
dec=s=>Uint8Array.from(atob(s.replaceAll('-','+').replaceAll('_','/')),c=>c.charCodeAt(0)).buffer,
tag=(c,n)=>{Object.defineProperty(c.prototype,Symbol.toStringTag,{value:n,configurable:true});Object.defineProperty(window,n,{value:c,writable:true,configurable:true})};
class AuthenticatorResponse{#c;constructor(k,c){if(k!==key)throw new TypeError('Illegal constructor');this.#c=dec(c)}get clientDataJSON(){return this.#c}}
class AuthenticatorAssertionResponse extends AuthenticatorResponse{#a;#s;#u;constructor(k,r){super(k,r?.client);this.#a=dec(r.auth);this.#s=dec(r.sig);this.#u=r.user?dec(r.user):null}
get authenticatorData(){return this.#a}get signature(){return this.#s}get userHandle(){return this.#u}}
class PublicKeyCredential{#i;#r;constructor(k,r){if(k!==key)throw new TypeError('Illegal constructor');this.#i=r.id;this.#r=new AuthenticatorAssertionResponse(k,r)}
get id(){return this.#i}get type(){return'public-key'}get rawId(){return dec(this.#i)}get response(){return this.#r}get authenticatorAttachment(){return'cross-platform'}
getClientExtensionResults(){return{}}
toJSON(){const r=this.#r;return{id:this.#i,rawId:this.#i,type:'public-key',authenticatorAttachment:'cross-platform',clientExtensionResults:{},response:{clientDataJSON:enc(r.clientDataJSON),authenticatorData:enc(r.authenticatorData),signature:enc(r.signature),...(r.userHandle?{userHandle:enc(r.userHandle)}:{})}}}
static async isUserVerifyingPlatformAuthenticatorAvailable(){return false}
static async isConditionalMediationAvailable(){return false}
static async getClientCapabilities(){return{conditionalCreate:false,conditionalGet:false,hybridTransport:true,passkeyPlatformAuthenticator:false,userVerifyingPlatformAuthenticator:false,relatedOrigins:false}}
static parseRequestOptionsFromJSON(o){return{...o,challenge:dec(o.challenge),...(o.allowCredentials?{allowCredentials:o.allowCredentials.map(c=>({...c,id:dec(c.id)}))}:{})}}}
if(window.Credential)Object.setPrototypeOf(PublicKeyCredential.prototype,Credential.prototype);
tag(AuthenticatorResponse,'AuthenticatorResponse');tag(AuthenticatorAssertionResponse,'AuthenticatorAssertionResponse');tag(PublicKeyCredential,'PublicKeyCredential');
const put=(n,f)=>Object.defineProperty(C,n,{value:f,writable:true,configurable:true,enumerable:true}),oldCreate=C.create;
put('create',async function create(o){if(!o?.publicKey)return oldCreate.call(this,o);throw no('NotSupportedError','Brume cannot create passkeys yet.')});
put('get',async function get(o){const p=o?.publicKey,s=o?.signal;if(!p)return oldGet.call(this,o);
s?.throwIfAborted();const gone=new Promise((_,bad)=>s?.addEventListener('abort',()=>bad(s.reason),{once:true}));
if(o.mediation==='conditional')return gone;
const ask=post(JSON.stringify({rp:p.rpId,challenge:enc(p.challenge),allow:[...(p.allowCredentials??[])].map(c=>enc(c.id)),uv:p.userVerification??'preferred'}));
const stop=()=>{post('cancel').catch(()=>{})};s?.addEventListener('abort',stop,{once:true});
try{const r=JSON.parse(await Promise.race([ask,gone]));if(r.error)throw no(r.error,r.message);return new PublicKeyCredential(key,r)}finally{s?.removeEventListener('abort',stop)}});
}}"#;

// --- the rules -------------------------------------------------------------

/// The origin a passkey answer is made out to, or None for a page that may not ask for one.
fn origin(scheme: &str, host: &str, port: isize) -> Option<String> {
    let fine = scheme == "https" || scheme == "http" && host == "localhost";
    let name = !host.is_empty() && host.bytes().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || b"-._".contains(&c));
    if !fine || !name || host.parse::<std::net::IpAddr>().is_ok() {
        return None;
    }
    Some(match (scheme, port) {
        (_, 0) | ("https", 443) | ("http", 80) => format!("{scheme}://{host}"),
        _ => format!("{scheme}://{host}:{port}"),
    })
}

/// Whether a page on `host` may use passkeys made for `rp`: its own, or those of the site it is a part of.
/// Never those of a suffix that many owners share, such as com, co.uk or github.io.
fn may_use(host: &str, rp: &str) -> bool {
    host == rp || host.strip_suffix(rp).is_some_and(|h| h.ends_with('.')) && psl::domain_str(rp).is_some()
}

#[derive(Debug, PartialEq)]
struct Ask {
    rp: String,
    /// The exact text the phone's signature covers.
    client: String,
    allow: Vec<Vec<u8>>,
    uv: String,
}

type Refusal = (&'static str, &'static str);
/// Reads what a page asked for. `host` and `origin` come from WebKit, never from the page.
fn read(m: &str, host: &str, origin: &str) -> Result<Ask, Refusal> {
    let bad = ("TypeError", "This passkey request is not valid.");
    let v: Value = serde_json::from_str(m).map_err(|_| bad)?;
    let rp = match &v["rp"] {
        Value::Null => host.to_string(),
        Value::String(s) => s.clone(),
        _ => return Err(bad),
    };
    if !may_use(host, &rp) {
        return Err(("SecurityError", "This passkey belongs to another site."));
    }
    let challenge = v["challenge"].as_str().and_then(unb64).ok_or(bad)?;
    let allow = v["allow"].as_array().filter(|a| a.len() <= 64).ok_or(bad)?;
    let allow = allow.iter().map(|i| i.as_str().and_then(unb64).filter(|i| (1..=1023).contains(&i.len()))).collect::<Option<_>>().ok_or(bad)?;
    let uv = v["uv"].as_str().filter(|u| ["required", "preferred", "discouraged"].contains(u)).unwrap_or("preferred").to_string();
    // The order and spelling are fixed by the standard. Neither value can hold a quote.
    let client = format!(r#"{{"type":"webauthn.get","challenge":"{}","origin":"{origin}","crossOrigin":false}}"#, b64(&challenge));
    Ok(Ask { rp, client, allow, uv })
}

/// Checks that the phone answered this request, and turns the answer into what the page gets.
fn answer(ask: &Ask, v: &Value) -> Option<Value> {
    let get = |k: &str| v[k].as_str().and_then(unb64).filter(|b| !b.is_empty());
    let (id, auth, sig) = (get("id")?, get("auth")?, get("sig")?);
    let user = get("user").map(|u| b64(&u));
    let flags = *auth.get(32).filter(|_| auth.len() >= 37)?;
    // Present, and checked by face, finger or code when the site insists.
    let person = flags & 1 != 0 && (ask.uv != "required" || flags & 4 != 0);
    let known = ask.allow.is_empty() || ask.allow.contains(&id);
    (auth[..32] == sha256(ask.rp.as_bytes()) && person && known)
        .then(|| json!({"id": b64(&id), "client": b64(ask.client.as_bytes()), "auth": b64(&auth), "sig": b64(&sig), "user": user}))
}

fn sha256(b: &[u8]) -> [u8; 32] {
    unsafe extern "C" {
        fn CC_SHA256(d: *const std::ffi::c_void, n: u32, out: *mut u8) -> *mut u8;
    }
    let mut out = [0; 32];
    unsafe { CC_SHA256(b.as_ptr().cast(), b.len() as u32, out.as_mut_ptr()) };
    out
}
fn b64(b: &[u8]) -> String {
    NSData::with_bytes(b).base64EncodedStringWithOptions(NSDataBase64EncodingOptions(0)).to_string().replace('+', "-").replace('/', "_").replace('=', "")
}
fn unb64(s: &str) -> Option<Vec<u8>> {
    if !s.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_') {
        return None;
    }
    let s = s.replace('-', "+").replace('_', "/") + &"==="[..(4 - s.len() % 4) % 4];
    NSData::initWithBase64EncodedString_options(NSData::alloc(), &ns(&s), NSDataBase64DecodingOptions(0)).map(|d| d.to_vec())
}

// --- one request -----------------------------------------------------------

struct Now {
    n: u64,
    win: u64,
    tab: Id,
    ask: Ask,
    host: String,
    child: Child,
    sheet: Option<Retained<NSAlert>>,
    reply: Reply,
}
thread_local! {
    /// One at a time in the whole app: there is one Bluetooth radio and one person.
    static NOW: RefCell<Option<Now>> = const { RefCell::new(None) };
    static COUNT: Cell<u64> = const { Cell::new(0) };
}
const CANCELLED: Refusal = ("NotAllowedError", "The passkey request was cancelled or timed out.");

fn send(r: &Reply, v: Result<Value, Refusal>) {
    let v = v.unwrap_or_else(|(name, message)| json!({"error": name, "message": message}));
    let s = ns(&v.to_string());
    r.call((Retained::as_ptr(&s) as *mut AnyObject, std::ptr::null_mut()));
}

/// A page sent something.
pub fn told(w: &Rc<Win>, tab: Id, m: &WKScriptMessage, r: Reply) {
    if let Err(e) = start(w, tab, m, &r) {
        send(&r, Err(e));
    }
}

fn start(w: &Rc<Win>, tab: Id, m: &WKScriptMessage, r: &Reply) -> Result<(), Refusal> {
    let no = |m| ("NotAllowedError", m);
    let (main, scheme, host, port) = unsafe {
        let f = m.frameInfo();
        let o = f.securityOrigin();
        (f.isMainFrame(), o.protocol().to_string(), o.host().to_string(), o.port())
    };
    if !main {
        return Err(no("Brume does not offer passkeys to embedded pages."));
    }
    let body = unsafe { m.body() }.downcast::<NSString>().map(|s| s.to_string()).unwrap_or_default();
    if body == "cancel" {
        gone(tab);
        return Err(CANCELLED);
    }
    if !app().settings.borrow().passkeys {
        return Err(no("Passkeys are turned off in Settings."));
    }
    let l = w.live(tab).ok_or(CANCELLED)?;
    let origin = origin(&scheme, &host, port).ok_or(("SecurityError", "Passkeys need a secure page."))?;
    // The address the person sees must agree with the frame that asks.
    if l.url().is_none_or(|u| crate::address::host(&u) != host) {
        return Err(("SecurityError", "This page is not at the address shown."));
    }
    if body.len() > 200_000 {
        return Err(("TypeError", "This passkey request is too long."));
    }
    let ask = read(&body, &host, &origin)?;
    if !w.visible().contains(&tab) || w.ns.attachedSheet().is_some() || NOW.with_borrow(|n| n.is_some()) {
        return Err(no("Brume cannot ask for a passkey right now."));
    }
    // Someone who said no three times is not asked again by the same page.
    if l.refused.get() >= 3 {
        w.toast("Reload the page to use a passkey");
        return Err(CANCELLED);
    }
    let n = COUNT.get() + 1;
    COUNT.set(n);
    let child = launch(n, &ask).ok_or(("UnknownError", "Brume could not start looking for the phone."))?;
    NOW.set(Some(Now { n, win: w.id, tab, ask, host, child, sheet: None, reply: r.clone() }));
    later(WAIT, move || finish(n, Err(CANCELLED)));
    Ok(())
}

fn launch(n: u64, ask: &Ask) -> Option<Child> {
    let mut c = Command::new(std::env::current_exe().ok()?);
    #[cfg(feature = "test-hooks")]
    if let Some(p) = std::env::var_os("BRUME_PHONE") {
        c = Command::new(p);
    }
    let mut c = c.arg("--passkey").stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().ok()?;
    let allow: Vec<_> = ask.allow.iter().map(|i| b64(i)).collect();
    let line = json!({"rp": ask.rp, "hash": b64(&sha256(ask.client.as_bytes())), "allow": allow, "uv": ask.uv != "discouraged"});
    // Stays open: the helper ends when it closes, so it never outlives Brume.
    let sent = writeln!(c.stdin.as_mut()?, "{line}");
    let out = c.stdout.take()?;
    if sent.is_err() {
        let _ = c.kill();
        let _ = c.wait();
        return None;
    }
    std::thread::spawn(move || {
        for l in std::io::BufReader::new(out.take(1_000_000)).lines().map_while(Result::ok) {
            on_main(move || heard(n, &l));
        }
        on_main(move || heard(n, r#"{"error":"ended"}"#));
    });
    Some(c)
}

/// The helper said something. `n` is the request it was started for.
fn heard(n: u64, line: &str) {
    let Ok(v) = serde_json::from_str::<Value>(line) else { return };
    let Some((win, rp, host)) = NOW.with_borrow(|x| x.as_ref().filter(|x| x.n == n).map(|x| (x.win, x.ask.rp.clone(), x.host.clone()))) else { return };
    let Some(w) = app().win(win) else { return finish(n, Err(CANCELLED)) };
    if let Some(code) = v["qr"].as_str().filter(|c| c.starts_with("FIDO:/")) {
        show(&w, n, code, &rp, &host)
    } else if v["seen"] == true {
        let a = NOW.with_borrow(|x| x.as_ref().and_then(|x| x.sheet.clone()));
        if let Some(a) = a {
            a.setInformativeText(&ns("Your phone is connected. Follow the steps on it."));
            a.setAccessoryView(None);
            a.layout();
        }
    } else if v["done"].is_object() {
        let r = NOW.with_borrow(|x| x.as_ref().and_then(|x| answer(&x.ask, &v["done"])));
        if r.is_none() {
            w.toast("Brume refused your phone's answer because it did not match the request");
        }
        finish(n, r.ok_or(("NotAllowedError", "The phone's answer did not match the request.")));
    } else if let Some(e) = v["error"].as_str() {
        w.toast(&match e {
            "none" => format!("Your phone has no passkey for {rp}"),
            "bluetooth" => "Allow Bluetooth for Brume in System Settings, under Privacy & Security".into(),
            "refused" => "The request was refused on your phone".into(),
            _ => "Your phone could not be reached. Check that Bluetooth is on for both".to_string(),
        });
        finish(n, Err(CANCELLED));
    }
}

fn show(w: &Win, n: u64, code: &str, rp: &str, host: &str) {
    let Some(img) = qr(code) else { return finish(n, Err(CANCELLED)) };
    if w.ns.attachedSheet().is_some() {
        return finish(n, Err(CANCELLED));
    }
    let a = NSAlert::new(mtm());
    a.setMessageText(&ns(&format!("Sign in to {rp} with your phone")));
    a.setInformativeText(&ns(&format!("{host} is asking for a passkey. Scan this code with the phone that has it, and keep Bluetooth on for both.\n\nOnly scan it if you are signing in now.")));
    a.addButtonWithTitle(&ns("Cancel"));
    let v = NSImageView::imageViewWithImage(&img, mtm());
    v.setFrame(rect(0.0, 0.0, 250.0, 250.0));
    v.setAccessibilityLabel(Some(&ns("QR code to scan with your phone")));
    a.setAccessoryView(Some(&v));
    let b = RcBlock::new(move |_: NSModalResponse| {
        // Also runs after `finish` closed it, when there is nothing left to cancel.
        let who = NOW.with_borrow(|x| x.as_ref().filter(|x| x.n == n).map(|x| (x.win, x.tab)));
        if let Some(l) = who.and_then(|(win, tab)| app().win(win)?.live(tab)) {
            l.refused.set(l.refused.get() + 1);
        }
        finish(n, Err(CANCELLED));
    });
    NOW.with_borrow_mut(|x| if let Some(x) = x { x.sheet = Some(a.clone()) });
    a.beginSheetModalForWindow_completionHandler(&w.ns, Some(&b));
}

/// Black on white in any theme, or phones may not read it.
fn qr(code: &str) -> Option<Retained<NSImage>> {
    #[link(name = "CoreImage", kind = "framework")]
    unsafe extern "C" {}
    unsafe {
        let f: Option<Retained<NSObject>> = msg_send![class!(CIFilter), filterWithName: &*ns("CIQRCodeGenerator")];
        let f = f?;
        let _: () = msg_send![&f, setValue: &*NSData::with_bytes(code.as_bytes()), forKey: &*ns("inputMessage")];
        let i: Option<Retained<NSObject>> = msg_send![&f, valueForKey: &*ns("outputImage")];
        let rep: Retained<NSImageRep> = msg_send![class!(NSCIImageRep), imageRepWithCIImage: &*i?];
        let size = rep.size();
        // Phones expect a white border four squares wide; one comes with the picture.
        let big = CGSize::new((size.width + 6.0) * 10.0, (size.height + 6.0) * 10.0);
        let draw = RcBlock::new(move |r: NSRect| {
            if let Some(c) = NSGraphicsContext::currentContext() {
                c.setImageInterpolation(NSImageInterpolation::None);
            }
            NSColor::whiteColor().setFill();
            NSBezierPath::fillRect(r);
            let edge = r.size.width * 3.0 / (size.width + 6.0);
            objc2::runtime::Bool::new(rep.drawInRect(rect(edge, edge, r.size.width - 2.0 * edge, r.size.height - 2.0 * edge)))
        });
        Some(NSImage::imageWithSize_flipped_drawingHandler(big, false, &draw))
    }
}

/// Ends request `n`: closes its window, stops the helper and tells the page.
fn finish(n: u64, r: Result<Value, Refusal>) {
    let Some(mut x) = NOW.with_borrow_mut(|x| x.take_if(|x| x.n == n)) else { return };
    let _ = x.child.kill();
    let _ = x.child.wait();
    if let (Some(a), Some(w)) = (&x.sheet, app().win(x.win)) {
        w.ns.endSheet(&a.window());
    }
    send(&x.reply, r);
}

/// The page that asked is leaving, or changed its mind.
pub fn gone(tab: Id) {
    if let Some(n) = NOW.with_borrow(|x| x.as_ref().filter(|x| x.tab == tab).map(|x| x.n)) {
        finish(n, Err(CANCELLED));
    }
}

// --- the helper process ----------------------------------------------------

#[derive(Debug)]
struct Ui;
impl UiCallback for Ui {
    fn request_pin(&self) -> Option<String> {
        None
    }
    fn request_touch(&self) {}
    fn processing(&self) {}
    fn fingerprint_enrollment_feedback(&self, _n: u32, _f: Option<EnrollSampleStatus>) {}
    fn cable_qr_code(&self, _t: CableRequestType, url: String) {
        println!("{}", json!({"qr": url}));
    }
    fn dismiss_qr_code(&self) {
        println!("{}", json!({"seen": true}));
    }
    fn cable_status_update(&self, _s: CableState) {}
}

/// `brume --passkey`: reads one request from standard input, prints the code to scan and then the phone's answer.
pub fn helper() {
    let mut line = String::new();
    if std::io::stdin().read_line(&mut line).is_err() {
        return;
    }
    std::thread::spawn(|| {
        let _ = std::io::stdin().read_to_end(&mut vec![]);
        std::process::exit(0);
    });
    let r = serde_json::from_str(&line).ok().and_then(|v| request(&v)).ok_or("bad".to_string()).and_then(|q| {
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().map_err(|_| "bad".to_string())?;
        rt.block_on(phone(&q)).map_err(|e| {
            match e {
                WebauthnCError::Ctap(CtapError::Ctap2NoCredentials) => "none",
                WebauthnCError::Ctap(CtapError::Ctap2OperationDenied | CtapError::Ctap2NotAllowed) => "refused",
                // 1 restricted, 2 denied.
                _ if (1..=2).contains(&unsafe { msg_send![class!(CBManager), authorization] }) => "bluetooth",
                _ => "failed",
            }
            .to_string()
        })
    });
    println!("{}", r.map_or_else(|e| json!({"error": e}), |v| json!({"done": v})));
}

/// The CTAP command: 2 is "sign with a passkey", then a map as the standard numbers it.
fn request(v: &Value) -> Option<Vec<u8>> {
    let text = |s: &str| Cbor::Text(s.into());
    let mut m = BTreeMap::from([(Cbor::Integer(1), text(v["rp"].as_str()?)), (Cbor::Integer(2), Cbor::Bytes(unb64(v["hash"].as_str()?)?))]);
    let allow = v["allow"].as_array()?.iter().map(|i| Some(Cbor::Map(BTreeMap::from([(text("id"), Cbor::Bytes(unb64(i.as_str()?)?)), (text("type"), text("public-key"))])))).collect::<Option<Vec<_>>>()?;
    if !allow.is_empty() {
        m.insert(Cbor::Integer(3), Cbor::Array(allow));
    }
    if v["uv"] == true {
        m.insert(Cbor::Integer(5), Cbor::Map(BTreeMap::from([(text("uv"), Cbor::Bool(true))])));
    }
    let mut q = vec![2];
    q.extend(serde_cbor_2::to_vec(&Cbor::Map(m)).ok()?);
    Some(q)
}

async fn phone(q: &[u8]) -> Result<Value, WebauthnCError> {
    let mut a = connect_cable_authenticator(CableRequestType::GetAssertion, &Ui).await?;
    let r = a.token.transmit_raw(q, &Ui).await?;
    // With a single passkey allowed, phones may leave out which one they used.
    parse(&r, q).ok_or(WebauthnCError::Cbor)
}

fn parse(r: &[u8], q: &[u8]) -> Option<Value> {
    let map = |v: Cbor| if let Cbor::Map(m) = v { Some(m) } else { None };
    let bytes = |v: Option<Cbor>| if let Some(Cbor::Bytes(b)) = v { Some(b) } else { None };
    let id = |v: Option<Cbor>| bytes(map(v?)?.remove(&Cbor::Text("id".into())));
    let mut m = map(serde_cbor_2::from_slice(r).ok()?)?;
    let one = || match map(serde_cbor_2::from_slice(q.get(1..)?).ok()?)?.remove(&Cbor::Integer(3))? {
        Cbor::Array(mut a) if a.len() == 1 => id(a.pop()),
        _ => None,
    };
    let which = id(m.remove(&Cbor::Integer(1))).or_else(one)?;
    let user = id(m.remove(&Cbor::Integer(4))).map(|u| b64(&u));
    Some(json!({"id": b64(&which), "auth": b64(&bytes(m.remove(&Cbor::Integer(2)))?), "sig": b64(&bytes(m.remove(&Cbor::Integer(3)))?), "user": user}))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn who_may_ask() {
        assert_eq!(origin("https", "accounts.google.com", 0).as_deref(), Some("https://accounts.google.com"));
        assert_eq!(origin("https", "a.com", 8443).as_deref(), Some("https://a.com:8443"));
        assert_eq!(origin("http", "localhost", 8000).as_deref(), Some("http://localhost:8000"));
        for (s, h) in [("http", "a.com"), ("http", "localhost.evil.com"), ("https", ""), ("file", ""), ("https", "1.2.3.4"), ("https", "::1"), ("brume", "settings"), ("https", "a\".com"), ("data", "a.com")] {
            assert_eq!(origin(s, h, 0), None, "{s} {h}");
        }
    }
    #[test]
    fn whose_passkeys() {
        for (h, r) in [("google.com", "google.com"), ("accounts.google.com", "google.com"), ("a.b.site.co.uk", "site.co.uk"), ("me.github.io", "me.github.io"), ("localhost", "localhost")] {
            assert!(may_use(h, r), "{h} {r}");
        }
        for (h, r) in [
            ("evil.com", "google.com"), ("evilgoogle.com", "google.com"), ("google.com.evil.com", "google.com"), ("google.com", "accounts.google.com"),
            ("google.com", "com"), ("site.co.uk", "co.uk"), ("me.github.io", "github.io"), ("a.com", ""), ("a.com", ".com"), ("a.com", ".a.com"), ("b.a.com", ".a.com"),
            ("google.com", "Google.com"), ("google.com", "google.com."), ("a.localhost", "localhost"), ("a.com", "https://a.com"),
        ] {
            assert!(!may_use(h, r), "{h} {r}");
        }
    }
    #[test]
    fn requests() {
        let o = "https://login.site.com";
        let ok = |m: &str| read(m, "login.site.com", o);
        let a = ok(r#"{"rp":"site.com","challenge":"AAEC_-8","allow":["AQI"],"uv":"required"}"#).unwrap();
        assert_eq!(a.client, r#"{"type":"webauthn.get","challenge":"AAEC_-8","origin":"https://login.site.com","crossOrigin":false}"#);
        assert_eq!((a.allow.clone(), a.rp.as_str()), (vec![vec![1, 2]], "site.com"));
        // Google sends about 2,000 bytes. Only the whole message has a limit.
        let long = b64(&[7; 1951]);
        assert!(ok(&format!(r#"{{"rp":"site.com","challenge":"{long}","allow":["AQI"]}}"#)).unwrap().client.contains(&long));
        // No site named means the page's own, and a page cannot say who it is.
        assert_eq!(ok(r#"{"challenge":"AA","allow":[],"origin":"https://bank.com"}"#).unwrap().rp, "login.site.com");
        assert_eq!(ok(r#"{"rp":"bank.com","challenge":"AA","allow":[]}"#).unwrap_err().0, "SecurityError");
        for m in ["", "[]", r#"{"rp":["site.com"],"challenge":"AA","allow":[]}"#, r#"{"challenge":"\",\"origin\":\"x","allow":[]}"#, r#"{"challenge":"AA","allow":[""]}"#, r#"{"challenge":"AA"}"#] {
            assert_eq!(ok(m).unwrap_err().0, "TypeError", "{m}");
        }
        // The answer must be for this site, with a person there, and one of the passkeys named.
        let reply = |rp: &str, flags: u8, id: &[u8]| {
            let mut auth = sha256(rp.as_bytes()).to_vec();
            auth.extend([flags, 0, 0, 0, 0]);
            json!({"id": b64(id), "auth": b64(&auth), "sig": "AQ", "user": "BQ"})
        };
        assert_eq!(answer(&a, &reply("site.com", 5, &[1, 2])).unwrap()["user"], "BQ");
        for r in [reply("bank.com", 5, &[1, 2]), reply("site.com", 1, &[1, 2]), reply("site.com", 4, &[1, 2]), reply("site.com", 5, &[9]), json!({}), json!({"id": "AQI", "auth": "AA", "sig": "AQ"})] {
            assert!(answer(&a, &r).is_none(), "{r}");
        }
    }
    #[test]
    fn phone_messages() {
        let q = request(&json!({"rp": "a.com", "hash": b64(&[7; 2]), "allow": ["AQI"], "uv": true})).unwrap();
        // Written out by hand from the CTAP standard.
        let want = [&[2, 0xa4, 1, 0x65][..], b"a.com", &[2, 0x42, 7, 7, 3, 0x81, 0xa2, 0x62], b"id", &[0x42, 1, 2, 0x64], b"type", &[0x6a], b"public-key", &[5, 0xa1, 0x62], b"uv", &[0xf5]].concat();
        assert_eq!(q, want);
        let r = parse(&[0xa3, 2, 0x41, 9, 3, 0x41, 8, 4, 0xa1, 0x62, b'i', b'd', 0x41, 6], &q).unwrap();
        assert_eq!(r, json!({"id": "AQI", "auth": "CQ", "sig": "CA", "user": "Bg"}));
        assert!(parse(&[], &q).is_none() && parse(&[0xa0], &q).is_none() && parse(&[0x80], &q).is_none());
        assert_eq!(b64(&sha256(b"")), "47DEQpj8HBSa-_TImW-5JCeuQeRkm5NMpJWZG3hSuFU");
    }
}
