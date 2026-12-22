// Added by Brume to blockers built on declarativeNetRequest, ahead of their own background code.
// It stands in for the parts of Chrome's interface that WebKit lacks and that would stop them at start.
if (globalThis.chrome?.runtime) {
  // WebKit's API objects drop what is set on them, so changed ones are stood in for.
  const over = (o, extra) => new Proxy({}, {
    get: (_, k) => Object.hasOwn(extra, k) ? extra[k] : typeof o[k] == "function" ? o[k].bind(o) : o[k],
    has: (_, k) => k in extra || k in o,
  });
  const setting = () => ({
    get: (_, f) => { const r = { value: undefined, levelOfControl: "not_controllable" }; return f ? void f(r) : Promise.resolve(r) },
    set: (_, f) => f ? void f() : Promise.resolve(),
    clear: (_, f) => f ? void f() : Promise.resolve(),
    onChange: { addListener() {}, removeListener() {}, hasListener: () => false },
  });
  const group = () => new Proxy({}, { get: (t, k) => typeof k == "string" ? t[k] ??= setting() : undefined });
  const api = globalThis.chrome, mine = {}, put = (k, v) => { mine[k] = v };
  if (!api.privacy) put("privacy", { network: group(), services: group(), websites: group() });
  if (!api.runtime.PlatformOs) put("runtime", over(api.runtime, { PlatformOs: { ANDROID: "android", CROS: "cros", LINUX: "linux", MAC: "mac", OPENBSD: "openbsd", WIN: "win" } }));
  if (api.webRequest) {
    const events = {}, w = api.webRequest;
    for (const k of ["onBeforeRequest", "onBeforeSendHeaders", "onSendHeaders", "onHeadersReceived", "onAuthRequired", "onBeforeRedirect", "onResponseStarted", "onCompleted", "onErrorOccurred"]) {
      const e = w[k];
      events["O" + k.slice(1) + "Options"] = {};
      // One socket address makes WebKit refuse the whole listener.
      if (e) events[k] = over(e, { addListener: (f, q, ...r) => e.addListener(f, q?.urls ? { ...q, urls: q.urls.filter(u => !/^wss?:/.test(u)) } : q, ...r) });
    }
    put("webRequest", over(w, events));
  }
  if (api.action) {
    const a = api.action, root = api.runtime.getURL("/"), local = p => typeof p == "string" && p.startsWith(root) ? p.slice(root.length - 1) : p, mine = {
      // WebKit only takes icon paths inside the extension, not full addresses.
      setIcon: (o, ...f) => a.setIcon(o?.path ? { ...o, path: typeof o.path == "object" ? Object.fromEntries(Object.entries(o.path).map(([k, p]) => [k, local(p)])) : local(o.path) } : o, ...f),
    };
    if (!a.setBadgeTextColor) mine.setBadgeTextColor = (_, f) => f ? void f() : Promise.resolve();
    put("action", over(a, mine));
  }
  if (api.declarativeNetRequest) {
    const d = api.declarativeNetRequest;
    // One rule WebKit can't use makes it refuse all of them, so that one is left out.
    const kind = name => (o, f) => {
      const p = (async () => {
        // "Then a query, a fragment or the end", in the words WebKit knows.
        const addRules = (o?.addRules ?? []).map(r => {
          const at = r.condition?.regexFilter, to = at?.replace("(?:\\?.*|#.*|$)", "([?#].*)?$");
          return at === to ? r : { ...r, condition: { ...r.condition, regexFilter: to } };
        });
        for (;;) try { return await d[name](o?.addRules ? { ...o, addRules } : o) } catch (e) {
          const at = /rule at index (\d+)/.exec(e?.message)?.[1];
          if (at === undefined || !addRules[at]) throw e;
          console.warn("Rule left out:", JSON.stringify(addRules.splice(at, 1)[0].condition), e.message.split(". ").slice(-2).join(". "));
        }
      })();
      return f ? void p.then(() => f(), e => { console.error(e); f() }) : p;
    };
    put("declarativeNetRequest", over(d, { updateDynamicRules: kind("updateDynamicRules"), updateSessionRules: kind("updateSessionRules") }));
  }
  // WebKit delivers events through the original `browser` object, so that one is left alone.
  Object.defineProperty(globalThis, "chrome", { value: over(api, mine), configurable: true, writable: true });
}
