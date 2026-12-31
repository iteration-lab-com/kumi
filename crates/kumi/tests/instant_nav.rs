//! Tests for instant navigation & dev static caching:
//! 1. `dev_static_file` (`KUMI_DEV_STATIC`): fonts cache with `max-age=86400`, CSS stays `no-cache`
//!    and gzips when `Accept-Encoding: gzip` is sent.
//! 2. `[ui] nav = true` and `data-nav` inject `/_kumi/ui.js` cleanly in both compiled and interpreter engines.
//! 3. `LIVE_JS` exposes `window.__kumi_live(url, hold)` to cleanly rebind/close SSE streams without a
//!    redundant catch-up fetch when `hold = 1`.
//! 4. `UI_JS` hover-prefetches links under `[data-nav]` / `script[data-nav]`, soft-navigates with zero
//!    redundant network calls, swaps SSE via `window.__kumi_live(url, 1)`, fires `kumi:nav`, and falls
//!    back to full navigation when stylesheets/islands differ.
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

fn kumi_bin() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_kumi"))
}

fn temp_dir(tag: &str) -> PathBuf {
    static N: AtomicUsize = AtomicUsize::new(0);
    let id = N.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("kumi-nav-{tag}-{}-{id}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn write_file(root: &Path, rel: &str, body: &str) {
    let p = root.join(rel);
    if let Some(parent) = p.parent() {
        std::fs::create_dir_all(parent).unwrap();
    }
    std::fs::write(p, body).unwrap();
}

#[test]
fn dev_static_file_caches_fonts_and_gzips_css() {
    let dir = temp_dir("dev-static");
    write_file(&dir, "geist.woff2", "wOF2-fake-font-bytes");
    let big_css = ".card { display: flex; gap: 1rem; padding: 1rem; }\n".repeat(40);
    write_file(&dir, "app.css", &big_css);

    let prev = std::env::var_os("KUMI_DEV_STATIC");
    // SAFETY: single-process test setting env var before calling dev_static_file, restored after.
    unsafe { std::env::set_var("KUMI_DEV_STATIC", &dir) };

    let font_req = kumi_rt::http::Req::test("GET", "/static/geist.woff2", "");
    let font_resp = kumi_rt::etag::dev_static_file(&font_req).expect("font served from disk");
    assert_eq!(font_resp.status, 200);
    assert_eq!(font_resp.ctype, "font/woff2");
    let font_cc = font_resp.headers.iter().find(|(k, _)| k == "cache-control").map(|(_, v)| v.as_str());
    assert_eq!(font_cc, Some("public, max-age=86400"), "fonts should cache in dev mode");

    let mut css_req = kumi_rt::http::Req::test("GET", "/static/app.css", "");
    css_req.headers.push(("accept-encoding".into(), "gzip, deflate".into()));
    let css_resp = kumi_rt::etag::dev_static_file(&css_req).expect("css served from disk");
    assert_eq!(css_resp.status, 200);
    let css_cc = css_resp.headers.iter().find(|(k, _)| k == "cache-control").map(|(_, v)| v.as_str());
    assert_eq!(css_cc, Some("public, no-cache"), "css must still revalidate in dev mode for 0ms edits");
    let enc = css_resp.headers.iter().find(|(k, _)| k == "content-encoding").map(|(_, v)| v.as_str());
    assert_eq!(enc, Some("gzip"), "dev css should be gzipped when client accepts gzip");
    assert!(css_resp.body.len() < big_css.len(), "gzipped body should be smaller than raw css");

    unsafe {
        if let Some(v) = prev {
            std::env::set_var("KUMI_DEV_STATIC", v);
        } else {
            std::env::remove_var("KUMI_DEV_STATIC");
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn ui_nav_config_injects_ui_js_with_data_nav_in_both_engines() {
    let dir = temp_dir("ui-nav-config");
    write_file(
        &dir,
        "kumi.toml",
        r#"name = "navdemo"
[ui]
nav = true
"#,
    );
    write_file(&dir, "schema.sql", "CREATE TABLE items (id INTEGER PRIMARY KEY);\n");
    write_file(
        &dir,
        "scripts/site/home/spec.toml",
        r#"kind = "page"
route = "GET /"
actor = "public"
title = "Home"

[[example]]
name = "injects ui.js with data-nav"
input = {}
ok = {}
html_contains = ["<script src=\"/_kumi/ui.js\" defer data-nav=\"\"></script>"]
"#,
    );
    write_file(&dir, "scripts/site/home/body.rs", "pub fn run(_cx: &mut Cx, _input: Input) -> Result<Output, Error> { Ok(Output {}) }\n");
    write_file(&dir, "scripts/site/home/view.html", "<nav><a href=\"/about\">About</a></nav><main>Home</main>\n");

    let engines = Command::new(kumi_bin()).args(["engines", "--json"]).current_dir(&dir).output().unwrap();
    assert!(engines.status.success(), "{}{}", String::from_utf8_lossy(&engines.stdout), String::from_utf8_lossy(&engines.stderr));
    let json = String::from_utf8_lossy(&engines.stdout);
    assert!(json.contains("\"different\":[]"), "{json}");
    assert!(json.contains("\"not_run\":[]"), "{json}");

    // `kumi engines` compares the two engines and does not judge the example itself: `kumi test` does.
    let tests = Command::new(kumi_bin()).args(["test"]).current_dir(&dir).output().unwrap();
    assert!(tests.status.success(), "{}{}", String::from_utf8_lossy(&tests.stdout), String::from_utf8_lossy(&tests.stderr));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn live_js_rebind_and_ui_js_hover_prefetch_and_soft_nav_work_together() {
    assert!(kumi_rt::live::LIVE_JS.len() < 4096, "LIVE_JS must remain under 4096 bytes (got {})", kumi_rt::live::LIVE_JS.len());

    const SCRIPT: &str = r#"
const assert = require('assert');

// Minimal DOM supporting attributes, childNodes, closest, querySelectorAll, morph, and EventSource.
class El {
  constructor(tag, attrs = {}, children = [], text = null) {
    this.nodeType = tag ? 1 : 3;
    this.tagName = tag ? tag.toUpperCase() : undefined;
    this.nodeName = tag ? tag.toUpperCase() : '#text';
    this.attrs = new Map(Object.entries(attrs));
    this.id = attrs.id || '';
    this.childNodes = [];
    this.parentNode = null;
    this.nodeValue = text;
    this._innerHTML = '';
    for (const c of children) this.appendChild(typeof c === 'string' ? new El(null, {}, [], c) : c);
  }
  get attributes() { return [...this.attrs.entries()].map(([name, value]) => ({ name, value })); }
  getAttribute(k) { return this.attrs.has(k) ? this.attrs.get(k) : null; }
  hasAttribute(k) { return this.attrs.has(k); }
  setAttribute(k, v) { this.attrs.set(k, String(v)); if (k === 'id') this.id = String(v); }
  removeAttribute(k) { this.attrs.delete(k); if (k === 'id') this.id = ''; }
  appendChild(c) { c.parentNode = this; this.childNodes.push(c); return c; }
  insertBefore(c, ref) {
    if (c.parentNode) { const old = c.parentNode.childNodes.indexOf(c); if (old >= 0) c.parentNode.childNodes.splice(old, 1); }
    c.parentNode = this;
    const i = ref ? this.childNodes.indexOf(ref) : -1;
    if (i >= 0) this.childNodes.splice(i, 0, c); else this.childNodes.push(c);
  }
  get lastChild() { return this.childNodes[this.childNodes.length - 1]; }
  remove() { if (this.parentNode) { const i = this.parentNode.childNodes.indexOf(this); if (i >= 0) this.parentNode.childNodes.splice(i, 1); } }
  replaceWith(n) { const i = this.parentNode.childNodes.indexOf(this); n.parentNode = this.parentNode; this.parentNode.childNodes[i] = n; }
  cloneNode() { return new El(this.tagName, Object.fromEntries(this.attrs), this.childNodes.map(c => c.cloneNode()), this.nodeValue); }
  get textContent() { return this.nodeType === 3 ? this.nodeValue : this.childNodes.map(c => c.textContent).join(''); }
  get innerHTML() { return this._innerHTML || this.textContent; }
  set innerHTML(v) { this._innerHTML = v; }
  matches(sel) {
    return sel.split(',').some(raw => {
      const s = raw.trim();
      if (s === 'a[href]') return this.tagName === 'A' && this.hasAttribute('href');
      if (s === 'link[rel="stylesheet"]') return this.tagName === 'LINK' && this.getAttribute('rel') === 'stylesheet';
      if (s === 'script[src]') return this.tagName === 'SCRIPT' && this.hasAttribute('src');
      if (s === 'script[src="/_kumi/live.js"]') return this.tagName === 'SCRIPT' && this.getAttribute('src') === '/_kumi/live.js';
      if (s === '[src$="live.js"]') return (this.getAttribute('src') || '').endsWith('live.js');
      if (s === 'script[data-nav]') return this.tagName === 'SCRIPT' && this.hasAttribute('data-nav');
      if (s === '[data-nav="keep"]') return this.getAttribute('data-nav') === 'keep';
      if (s === 'head>title') return this.tagName === 'TITLE';
      if (s.startsWith('[') && s.endsWith(']')) return this.hasAttribute(s.slice(1, -1));
      if (s.startsWith('#')) return this.id === s.slice(1);
      return this.tagName === s.toUpperCase();
    });
  }
  closest(sel) { let cur = this; while (cur) { if (cur.nodeType === 1 && cur.matches(sel)) return cur; cur = cur.parentNode; } return null; }
  querySelectorAll(sel) {
    const out = [];
    const walk = n => { for (const c of n.childNodes) { if (c.nodeType === 1) { if (c.matches(sel)) out.push(c); walk(c); } } };
    walk(this);
    return out;
  }
  querySelector(sel) { return this.querySelectorAll(sel)[0] || null; }
}

const makeDoc = (title, cssHref, mainText, hasLive, extraScript) => {
  const head = new El('head', {}, [
    new El('title', {}, [title]),
    new El('link', { rel: 'stylesheet', href: cssHref }),
  ]);
  const linkProjects = new El('a', { href: '/projects', id: 'lnk-projects' }, ['Projects']);
  const linkKeep = new El('a', { href: '/projects?page=2', id: 'lnk-keep', 'data-nav': 'keep' }, ['Page 2']);
  const linkIsland = new El('a', { href: '/island-page', id: 'lnk-island' }, ['Island']);
  const filterForm = new El('form', { method: 'get', action: '/projects', 'data-nav': 'keep', id: 'filter-form' }, [
    new El('input', { name: 'q', value: 'acme' }),
  ]);
  const bodyChildren = [
    new El('nav', { 'data-nav': '' }, [linkProjects, linkKeep, linkIsland]),
    filterForm,
    new El('main', hasLive ? { 'data-live': '', id: 'main' } : { id: 'main' }, [mainText]),
  ];
  if (hasLive) bodyChildren.push(new El('script', { src: '/_kumi/live.js' }));
  if (extraScript) bodyChildren.push(new El('script', { src: extraScript }));
  const body = new El('body', {}, bodyChildren);
  const root = new El('html', {}, [head, body]);
  return {
    root, head, body, title, linkProjects, linkKeep, linkIsland, filterForm,
    querySelector: s => root.querySelector(s),
    querySelectorAll: s => root.querySelectorAll(s),
    getElementById: id => root.querySelector('#' + id),
  };
};

const initial = makeDoc('Overview', '/static/app.css', 'Overview Page', true);
// Simulate Cloudflare /cdn-cgi/* and third-party scripts injected only on the initial page:
// soft-nav must ignore them instead of falling back to full page reloads.
initial.body.appendChild(new El('script', { src: '/cdn-cgi/scripts/5c5dd728/cloudflare-static/email-decode.min.js' }));
initial.body.appendChild(new El('script', { src: 'https://static.cloudflareinsights.com/beacon.min.js' }));
const listeners = {};
const navEvents = [];
const pushed = [];
const replaced = [];
const sources = [];
const fetches = [];
let scrolled = 0;

globalThis.FormData = class {
  constructor(form) {
    this._entries = form.querySelectorAll('input').map(i => [i.getAttribute('name'), i.getAttribute('value') || '']);
  }
  entries() { return this._entries; }
};
globalThis.CustomEvent = class { constructor(type, init) { this.type = type; this.bubbles = !!init?.bubbles; this.detail = init?.detail; } };
globalThis.location = { href: 'http://localhost/', origin: 'http://localhost', pathname: '/', search: '', hash: '' };
globalThis.history = {
  pushState: (_s, _t, u) => {
    pushed.push(u);
    const parsed = new URL(u, 'http://localhost');
    globalThis.location.pathname = parsed.pathname;
    globalThis.location.search = parsed.search;
    globalThis.location.href = parsed.href;
  },
  replaceState: (_s, _t, u) => {
    replaced.push(u);
    const parsed = new URL(u, 'http://localhost');
    globalThis.location.pathname = parsed.pathname;
    globalThis.location.search = parsed.search;
    globalThis.location.href = parsed.href;
  },
};
globalThis.window = globalThis;
globalThis.scrollTo = () => { scrolled++; };
globalThis.addEventListener = (k, f) => { (listeners['win:' + k] ||= []).push(f); };
globalThis.document = {
  readyState: 'complete',
  activeElement: null,
  body: initial.body,
  title: initial.title,
  querySelector: s => initial.querySelector(s),
  querySelectorAll: s => initial.querySelectorAll(s),
  getElementById: id => initial.getElementById(id),
  addEventListener: (k, f) => { (listeners[k] ||= []).push(f); },
  dispatchEvent: ev => { if (ev.type === 'kumi:nav') navEvents.push(ev); for (const fn of listeners[ev.type] || []) fn(ev); },
};

globalThis.EventSource = class {
  constructor(url) { this.url = url; this.readyState = 0; this.closed = false; this.handlers = {}; sources.push(this); }
  addEventListener(k, f) { this.handlers[k] = f; }
  close() { this.closed = true; }
};

const pages = {
  '/projects': makeDoc('Projects', '/static/app.css', 'Projects List', true),
  '/projects?page=2': makeDoc('Projects P2', '/static/app.css', 'Projects Page 2', true),
  '/projects?q=acme': makeDoc('Projects Acme', '/static/app.css', 'Filtered Acme', true),
  '/island-page': makeDoc('Island', '/static/app.css', 'Island View', false, '/_kumi/islands/lab_talk.abc123.js'),
};
globalThis.DOMParser = class {
  parseFromString(text) { return pages[text]; }
};
globalThis.fetch = async (url) => {
  fetches.push(url);
  return { ok: true, url: 'http://localhost' + url, headers: { get: () => 'text/html; charset=utf-8' }, text: async () => url };
};

eval(process.env.LIVE_JS);
eval(process.env.UI_JS);

(async () => {
  assert.strictEqual(sources.length, 1);
  assert.strictEqual(sources[0].url, '/');
  assert.strictEqual(typeof globalThis.__kumi_live, 'function');

  // 1. Hover prefetches /projects once.
  for (const fn of listeners.pointerover) fn({ target: initial.linkProjects });
  await new Promise(r => setImmediate(r));
  assert.deepStrictEqual(fetches, ['/projects']);

  // 2. Clicking /projects uses the prefetched response (ZERO additional fetch!), morphs body,
  //    pushes history, closes old EventSource, opens new EventSource with hold=1 (ZERO onopen fetch!).
  let prevented = false;
  for (const fn of listeners.click) fn({ target: initial.linkProjects, button: 0, preventDefault: () => { prevented = true; } });
  await new Promise(r => setImmediate(r));
  assert.strictEqual(prevented, true);
  assert.deepStrictEqual(fetches, ['/projects'], 'click must reuse prefetched response without refetching');
  assert.strictEqual(document.title, 'Projects');
  assert.strictEqual(document.getElementById('main').textContent, 'Projects List');
  assert.deepStrictEqual(pushed, ['/projects']);
  assert.strictEqual(scrolled, 1);
  assert.strictEqual(navEvents.length, 1);
  assert.strictEqual(navEvents[0].detail.url, '/projects');
  assert.strictEqual(sources[0].closed, true, 'old EventSource must be closed on soft-nav');
  assert.strictEqual(sources.length, 2);
  assert.strictEqual(sources[1].url, '/projects');

  // Opening the new stream after soft-nav must NOT trigger a redundant catch-up fetch (hold = 1).
  sources[1].readyState = 1;
  sources[1].onopen();
  assert.deepStrictEqual(fetches, ['/projects'], 'first onopen after soft-nav must not double-fetch');

  // Reconnect after soft-nav DOES trigger catch-up fetch.
  sources[1].onopen();
  assert.deepStrictEqual(fetches, ['/projects', '/projects']);

  // 2b. Clicking a `data-nav="keep"` link morphs in place with replaceState and preserves scroll.
  const scrollBeforeKeep = scrolled;
  const pushedBeforeKeep = pushed.length;
  for (const fn of listeners.click) fn({ target: initial.linkKeep, button: 0, preventDefault: () => {} });
  await new Promise(r => setImmediate(r));
  assert.strictEqual(document.getElementById('main').textContent, 'Projects Page 2');
  assert.strictEqual(pushed.length, pushedBeforeKeep, 'data-nav="keep" must use replaceState, not pushState');
  assert.deepStrictEqual(replaced, ['/projects?page=2']);
  assert.strictEqual(scrolled, scrollBeforeKeep, 'data-nav="keep" must preserve scroll position');
  assert.strictEqual(document.body.hasAttribute('data-loading'), false, 'data-loading must clear after soft-nav');
  assert.strictEqual(navEvents[navEvents.length - 1].detail.keep, true);

  // 2c. Submitting a GET `<form data-nav="keep">` serializes inputs, uses replaceState, and keeps scroll.
  let formPrevented = false;
  for (const fn of listeners.submit) fn({ target: initial.filterForm, defaultPrevented: false, preventDefault: () => { formPrevented = true; } });
  await new Promise(r => setImmediate(r));
  assert.strictEqual(formPrevented, true);
  assert.strictEqual(document.getElementById('main').textContent, 'Filtered Acme');
  assert.deepStrictEqual(replaced, ['/projects?page=2', '/projects?q=acme']);
  assert.strictEqual(scrolled, scrollBeforeKeep, 'GET form data-nav="keep" must preserve scroll position');

  // 2d. Same-page #hash popstate must NOT refetch or morph the page.
  const fetchesBeforeHash = fetches.length;
  globalThis.location.hash = '#section-a';
  globalThis.location.href = 'http://localhost/projects?q=acme#section-a';
  for (const fn of listeners['win:popstate'] || []) fn({});
  await new Promise(r => setImmediate(r));
  assert.strictEqual(fetches.length, fetchesBeforeHash, 'hash-only popstate must not fetch or morph');
  assert.strictEqual(document.getElementById('main').textContent, 'Filtered Acme');

  // 3. Clicking a page with a different island script falls back to full navigation (location.href).
  for (const fn of listeners.click) fn({ target: initial.linkIsland, button: 0, preventDefault: () => {} });
  await new Promise(r => setImmediate(r));
  assert.strictEqual(location.href, '/island-page', 'mismatched island script must fall back to full navigation');

  // 4. __kumi_live(null) cleanly closes active EventSource when leaving live pages.
  globalThis.__kumi_live(null);
  assert.strictEqual(sources[1].closed, true);

  console.log('ok');
})().catch(e => { console.error(e); process.exit(1); });
"#;

    let out = match Command::new("node").arg("-e").arg(SCRIPT).env("LIVE_JS", kumi_rt::live::LIVE_JS).env("UI_JS", kumi_rt::ui::UI_JS).output() {
        Ok(out) => out,
        Err(e) => {
            println!("skipped: Node not installed ({e})");
            return;
        }
    };
    assert!(
        out.status.success() && String::from_utf8_lossy(&out.stdout).trim() == "ok",
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
}

#[test]
fn live_js_hot_swaps_css_without_fouc_and_reloads_safely_on_js_change() {
    const SCRIPT: &str = r#"
const assert = require('assert');

function makeHarness({ activeTag = null, dialogOpen = false, extraScripts = [], extraCss = [], storage = null } = {}) {
  class El {
    constructor(tag, attrs = {}) {
      this.nodeType = 1;
      this.tagName = tag;
      this.attrs = new Map(Object.entries(attrs));
      this.parentNode = null;
      this.children = [];
      this.onload = null;
      this.onerror = null;
    }
    get attributes() { return [...this.attrs.entries()].map(([name, value]) => ({ name, value })); }
    getAttribute(k) { return this.attrs.has(k) ? this.attrs.get(k) : null; }
    setAttribute(k, v) { this.attrs.set(k, v); }
    get nextSibling() {
      if (!this.parentNode) return null;
      const i = this.parentNode.children.indexOf(this);
      return i >= 0 && i + 1 < this.parentNode.children.length ? this.parentNode.children[i + 1] : null;
    }
    insertBefore(node, ref) {
      node.parentNode = this;
      const i = ref ? this.children.indexOf(ref) : -1;
      if (i >= 0) this.children.splice(i, 0, node);
      else this.children.push(node);
      return node;
    }
    appendChild(node) { return this.insertBefore(node, null); }
    remove() {
      if (!this.parentNode) return;
      const i = this.parentNode.children.indexOf(this);
      if (i >= 0) this.parentNode.children.splice(i, 1);
      this.parentNode = null;
    }
  }

  const head = new El('HEAD');
  head.appendChild(new El('LINK', { rel: 'stylesheet', href: '/static/app.css?v=111' }));
  head.appendChild(new El('LINK', { rel: 'stylesheet', href: '/_kumi/app.aaa.css' }));
  // Third-party / extension / Cloudflare /cdn-cgi/* stylesheets & scripts must be ignored and never trigger reloads.
  head.appendChild(new El('LINK', { rel: 'stylesheet', href: 'chrome-extension://ext/dark.css' }));
  for (const href of extraCss) head.appendChild(new El('LINK', { rel: 'stylesheet', href }));
  const scripts = [
    new El('SCRIPT', { src: '/static/app.js?v=111' }),
    new El('SCRIPT', { src: '/_kumi/live.js' }),
    new El('SCRIPT', { src: 'https://cdn.example.com/analytics.js' }),
    new El('SCRIPT', { src: '/cdn-cgi/scripts/5c5dd728/cloudflare-static/email-decode.min.js' }),
    ...extraScripts.map(src => new El('SCRIPT', { src })),
  ];

  let liveHtml = '<p>v1</p>';
  let swaps = 0;
  const liveRoot = { get innerHTML() { return liveHtml; }, set innerHTML(v) { liveHtml = v; swaps++; } };
  const listeners = { focusout: [], close: [] };
  let reloads = 0;
  const sources = [];

  const doc = {
    title: 'Dash',
    head,
    activeElement: activeTag ? { tagName: activeTag, isContentEditable: false } : null,
    _dialogOpen: dialogOpen,
    createElement: (tag) => new El(tag.toUpperCase()),
    querySelector: (s) => {
      if (s === '[data-live]') return liveRoot;
      if (s === 'dialog[open]') return doc._dialogOpen ? { tagName: 'DIALOG' } : null;
      return null;
    },
    querySelectorAll: (s) => {
      if (s === 'link[rel="stylesheet"]') return head.children.filter(c => c.tagName === 'LINK' && c.getAttribute('rel') === 'stylesheet');
      if (s === 'script[src]') return scripts;
      return [];
    },
    addEventListener: (ev, fn) => { if (listeners[ev]) listeners[ev].push(fn); },
    dispatchEvent: () => {},
  };

  globalThis.CustomEvent = class { constructor(type, init) { this.type = type; this.detail = init?.detail; } };
  globalThis.document = doc;
  globalThis.location = { pathname: '/dash', search: '', reload: () => { reloads++; } };
  if (storage) {
    globalThis.sessionStorage = storage;
  } else {
    delete globalThis.sessionStorage;
  }
  globalThis.DOMParser = class {
    parseFromString(raw) {
      const m = JSON.parse(raw);
      return {
        title: 'Dash',
        querySelector: (s) => s === '[data-live]' ? { innerHTML: m.html } : null,
        querySelectorAll: (s) => {
          if (s === 'link[rel="stylesheet"]') return (m.css || []).map(href => new El('LINK', { rel: 'stylesheet', href }));
          if (s === 'script[src]') return (m.js || []).map(src => new El('SCRIPT', { src }));
          return [];
        },
      };
    }
  };
  globalThis.EventSource = class {
    constructor(url) { this.url = url; this.closed = false; this.handlers = {}; sources.push(this); }
    addEventListener(k, f) { this.handlers[k] = f; }
    close() { this.closed = true; }
  };
  globalThis.fetch = () => new Promise(() => {});

  eval(process.env.LIVE_JS);
  return {
    head, doc, listeners, sources,
    get html() { return liveHtml; },
    get swaps() { return swaps; },
    get reloads() { return reloads; },
    cssHrefs: () => head.children.filter(c => c.tagName === 'LINK').map(c => c.getAttribute('href')),
    push: (m) => sources[0].handlers.html({ data: JSON.stringify(m) }),
  };
}

(async () => {
  // 1. Same same-origin assets (even without third-party analytics/extension) -> morphs immediately, no reload.
  {
    const h = makeHarness();
    h.push({
      html: '<p>v2</p>',
      css: ['/static/app.css?v=111', '/_kumi/app.aaa.css'],
      js: ['/static/app.js?v=111', '/_kumi/live.js'],
    });
    assert.strictEqual(h.html, '<p>v2</p>');
    assert.strictEqual(h.reloads, 0);
  }

  // 2. CSS-only change -> inserts new <link> in cascade order, waits for onload (zero FOUC), latest push wins!
  {
    const h = makeHarness();
    h.push({
      html: '<p>new-ui-1</p>',
      css: ['/static/app.css?v=222', '/_kumi/app.aaa.css'],
      js: ['/static/app.js?v=111', '/_kumi/live.js'],
    });
    // Before onload: old link still present (zero FOUC), new link placed right after old link (before Tailwind), DOM not morphed yet.
    assert.deepStrictEqual(h.cssHrefs(), [
      '/static/app.css?v=111',
      '/static/app.css?v=222',
      '/_kumi/app.aaa.css',
      'chrome-extension://ext/dark.css',
    ]);
    assert.strictEqual(h.html, '<p>v1</p>', 'DOM must not morph before new CSS loads');
    assert.strictEqual(h.reloads, 0);

    // Another push arrives while CSS is still downloading -> stays queued, will win on onload.
    h.push({
      html: '<p>new-ui-2</p>',
      css: ['/static/app.css?v=222', '/_kumi/app.aaa.css'],
      js: ['/static/app.js?v=111', '/_kumi/live.js'],
    });
    assert.strictEqual(h.html, '<p>v1</p>');

    // Fire onload on the newly inserted stylesheet.
    const newLink = h.head.children.find(c => c.getAttribute('href') === '/static/app.css?v=222');
    assert(newLink && typeof newLink.onload === 'function');
    newLink.onload();

    // Old link removed, exact cascade order preserved, latest push morphed in, zero reload!
    assert.deepStrictEqual(h.cssHrefs(), [
      '/static/app.css?v=222',
      '/_kumi/app.aaa.css',
      'chrome-extension://ext/dark.css',
    ]);
    assert.strictEqual(h.html, '<p>new-ui-2</p>');
    assert.strictEqual(h.reloads, 0);
  }

  // 3. JS change while idle -> closes SSE, does NOT morph incompatible HTML, calls location.reload().
  {
    const h = makeHarness();
    h.push({
      html: '<p>incompatible-v3</p>',
      css: ['/static/app.css?v=222', '/_kumi/app.aaa.css'],
      js: ['/static/app.js?v=222', '/_kumi/live.js'],
    });
    assert.strictEqual(h.html, '<p>v1</p>', 'must not morph HTML against stale JS');
    assert.strictEqual(h.sources[0].closed, true);
    assert.strictEqual(h.reloads, 1);
  }

  // 4. JS change while focused in <input> AND <dialog open> -> defers reload until both clear!
  {
    const h = makeHarness({ activeTag: 'INPUT', dialogOpen: true });
    h.push({
      html: '<p>incompatible-v4</p>',
      css: ['/static/app.css?v=111', '/_kumi/app.aaa.css'],
      js: ['/static/app.js?v=333', '/_kumi/live.js'],
    });
    assert.strictEqual(h.html, '<p>v1</p>');
    assert.strictEqual(h.reloads, 0, 'must defer reload while user is typing in dialog');
    assert.strictEqual(h.sources[0].closed, true);

    // User blurs input, but dialog is still open -> still deferred.
    h.doc.activeElement = null;
    for (const fn of h.listeners.focusout) fn();
    await new Promise(r => setTimeout(r, 15));
    assert.strictEqual(h.reloads, 0, 'must still defer while dialog is open');

    // User closes dialog -> reloads exactly once!
    h.doc._dialogOpen = false;
    for (const fn of h.listeners.close) fn();
    await new Promise(r => setTimeout(r, 15));
    assert.strictEqual(h.reloads, 1);
  }

  // 5. Cloudflare /cdn-cgi/* scripts & stylesheets on initial HTML (absent in SSE push) -> 0 reloads, morphs immediately!
  {
    const h = makeHarness({
      extraCss: ['/cdn-cgi/styles/cf.errors.css'],
      extraScripts: ['/cdn-cgi/zaraz/s.js', '/cdn-cgi/challenge-platform/scripts/jsd/main.js'],
    });
    h.push({
      html: '<p>cf-ok</p>',
      css: ['/static/app.css?v=111', '/_kumi/app.aaa.css'],
      js: ['/static/app.js?v=111', '/_kumi/live.js'],
    });
    assert.strictEqual(h.html, '<p>cf-ok</p>');
    assert.strictEqual(h.reloads, 0, '/cdn-cgi/* scripts/styles must never trigger a reload');
  }

  // 6. Unknown same-origin proxy script missing from SSE push -> sessionStorage circuit breaker
  //    reloads at most once within 15s (never loops infinitely), yet still reloads on a real JS deploy!
  {
    const store = new Map();
    const storage = {
      getItem: k => (store.has(k) ? store.get(k) : null),
      setItem: (k, v) => store.set(k, String(v)),
    };
    const h1 = makeHarness({ extraScripts: ['/_proxy/injected.js'], storage });
    h1.push({
      html: '<p>after-first-push</p>',
      css: ['/static/app.css?v=111', '/_kumi/app.aaa.css'],
      js: ['/static/app.js?v=111', '/_kumi/live.js'],
    });
    assert.strictEqual(h1.reloads, 1, 'first mismatch triggers one reload');

    // Simulated reload with same proxy script still injected on initial HTML: circuit breaker trips,
    // does NOT reload again, and morphs content normally.
    const h2 = makeHarness({ extraScripts: ['/_proxy/injected.js'], storage });
    h2.push({
      html: '<p>no-loop-morphed</p>',
      css: ['/static/app.css?v=111', '/_kumi/app.aaa.css'],
      js: ['/static/app.js?v=111', '/_kumi/live.js'],
    });
    assert.strictEqual(h2.reloads, 0, 'circuit breaker must stop infinite reload loops');
    assert.strictEqual(h2.html, '<p>no-loop-morphed</p>');

    // A genuine subsequent deploy with a new JS asset hash STILL triggers a clean reload!
    h2.push({
      html: '<p>real-deploy</p>',
      css: ['/static/app.css?v=111', '/_kumi/app.aaa.css'],
      js: ['/static/app.js?v=999', '/_kumi/live.js'],
    });
    assert.strictEqual(h2.reloads, 1, 'real JS hash change must still reload');
  }

  console.log('ok');
  process.exit(0);
})().catch(e => { console.error(e); process.exit(1); });
"#;

    let out = match Command::new("node").arg("-e").arg(SCRIPT).env("LIVE_JS", kumi_rt::live::LIVE_JS).output() {
        Ok(out) => out,
        Err(e) => {
            println!("skipped: Node not installed ({e})");
            return;
        }
    };
    assert!(
        out.status.success() && String::from_utf8_lossy(&out.stdout).trim() == "ok",
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
}
