//! Declarative UI runtime (`/_kumi/ui.js`), DOM-morphing `live.js`, and static `E095`/`E096`
//! checks on `data-action` and `data-state`.
use crate::pgkit;
use pgkit::*;
use std::path::Path;
use std::process::Command;

fn app(dir: &Path) {
    let _ = std::fs::remove_dir_all(dir);
    write(dir, "kumi.toml", "name = \"uiapp\"\nseed = \"seed.sql\"\n");
    write(dir, "schema.sql", "CREATE TABLE items (id INTEGER PRIMARY KEY AUTOINCREMENT, name TEXT NOT NULL, done INTEGER NOT NULL DEFAULT 0);\n");
    write(dir, "seed.sql", "INSERT INTO items (id, name, done) VALUES (1, 'Milk', 0);\n");
    write(dir, "layouts/main.html", "<!doctype html><html><head><title>{{ title }}</title></head><body>{{ content }}</body></html>\n");
    script(
        dir,
        "items/plain",
        r#"kind = "page"
route = "GET /plain"
actor = "public"
title = "Plain"
layout = "main"

[output]
n = "int"

[[example]]
name = "ok"
input = {}
ok = { n = 1 }
"#,
        "pub fn run(_cx: &mut Cx, _input: Input) -> Result<Output, Error> {\n    Ok(Output { n: 1 })\n}\n",
    );
    write(dir, "scripts/items/plain/view.html", "<div data-state=\"open\"><p>{{ n }}</p></div>\n");
    script(
        dir,
        "items/index",
        r#"kind = "page"
route = "GET /items"
actor = "public"
title = "Items"
layout = "main"

[output]
items = "rows:all"

[effects]
read = ["items"]

[query.all]
sql = "SELECT id, name, done FROM items ORDER BY id"
args = {}
returns = "many"
allow_scan = true

[[example]]
name = "lists items"
seed = "INSERT INTO items (id, name, done) VALUES (1, 'Milk', 0);"
input = {}
ok = {}
html_contains = ["Milk", "/_kumi/ui.js"]
"#,
        "pub fn run(cx: &mut Cx, _input: Input) -> Result<Output, Error> {\n    Ok(Output { items: cx.db.all()? })\n}\n",
    );
    write(
        dir,
        "scripts/items/index/view.html",
        r##"<div data-state='{"tab":"all","modal":false}' data-sync-url="tab">
  <button data-on:click="tab='open'">Open</button>
  <button data-on:click="!modal">Toggle</button>
  <section id="items-list" data-region>
    {% for item in items %}
      <div data-key="item-{{ item.id }}">{{ item.name }}
        <button data-action="POST /items/{{ item.id }}/toggle" data-target="#items-list">Done</button>
      </div>
    {% end %}
  </section>
</div>
"##,
    );
    script(
        dir,
        "items/toggle",
        r#"kind = "action"
route = "POST /items/:id/toggle"
actor = "public"
redirect = "/items"

[input]
id = { type = "int", min = 1 }

[output]
done = "int"

[errors]
not_found = 404

[effects]
write = ["items"]

[query.flip]
sql = "UPDATE items SET done = 1 - done WHERE id = :id"
args = { id = "int" }
returns = "exec"

[query.one]
sql = "SELECT done FROM items WHERE id = :id"
args = { id = "int" }
returns = "one?"

[[example]]
name = "toggles"
seed = "INSERT INTO items (id, name, done) VALUES (1, 'Milk', 0);"
input = { id = 1 }
ok = { done = 1 }

[[example]]
name = "missing item"
input = { id = 99 }
err = "not_found"
"#,
        "pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {\n    let Some(row) = cx.db.one(input.id)? else { return Err(Error::NotFound); };\n    cx.db.flip(input.id)?;\n    Ok(Output { done: 1 - row.done })\n}\n",
    );
}

#[test]
fn ui_static_checks_catch_bad_actions_and_state_and_runtime_is_injected_only_where_used() {
    let dir = tmp("checks");
    app(&dir);
    let (ok, out) = kumi(&dir, &["test"]);
    assert!(ok, "{out}");

    // Unknown route in data-action -> E095.
    let view = dir.join("scripts/items/index/view.html");
    let orig = std::fs::read_to_string(&view).unwrap();
    std::fs::write(&view, orig.replace("POST /items/{{ item.id }}/toggle", "POST /items/{{ item.id }}/nope")).unwrap();
    let (ok, out) = kumi(&dir, &["check"]);
    assert!(!ok && out.contains("E095") && out.contains("POST /items/{{ item.id }}/nope"), "{out}");

    // Wrong method in data-action -> E095.
    std::fs::write(&view, orig.replace("POST /items/{{ item.id }}/toggle", "DELETE /items/{{ item.id }}/toggle")).unwrap();
    let (ok, out) = kumi(&dir, &["check"]);
    assert!(!ok && out.contains("E095"), "{out}");

    // Malformed JSON in data-state -> E096.
    std::fs::write(&view, orig.replace(r#"{"tab":"all","modal":false}"#, "{tab: 'all'}")).unwrap();
    let (ok, out) = kumi(&dir, &["check"]);
    assert!(!ok && out.contains("E096"), "{out}");

    // Restore valid view, build and start server.
    std::fs::write(&view, &orig).unwrap();
    let db = tmp("ui.db");
    let server = Server::start(&build_plain(&dir), db.to_str().unwrap(), "ui", &[]).unwrap();

    // Plain page has NO ui.js tag (zero bytes overhead).
    let (status, _, body) = request(&server.addr, "GET", "/plain", &[("accept", "text/html")], "");
    assert_eq!(status, 200);
    assert!(!body.contains("/_kumi/ui.js"), "plain page must not inject ui.js: {body}");

    // Interactive page DOES inject /_kumi/ui.js.
    let (status, _, body) = request(&server.addr, "GET", "/items", &[("accept", "text/html")], "");
    assert_eq!(status, 200);
    assert!(body.contains(r#"<script src="/_kumi/ui.js" defer></script></body>"#), "{body}");

    // /_kumi/ui.js is served with a strong ETag and answers 304 on If-None-Match.
    let (status, head, js_body) = request(&server.addr, "GET", "/_kumi/ui.js", &[], "");
    assert_eq!(status, 200, "{head}");
    assert!(js_body.contains("data-action") && js_body.contains("data-state"), "{js_body}");
    let etag = head
        .lines()
        .find_map(|l| l.split_once(':').filter(|(k, _)| k.eq_ignore_ascii_case("etag")).map(|(_, v)| v.trim().to_string()))
        .expect("etag on /_kumi/ui.js");
    let (status, _, _) = request(&server.addr, "GET", "/_kumi/ui.js", &[("if-none-match", &etag)], "");
    assert_eq!(status, 304);

    drop(server);
    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::remove_file(&db);
}

#[test]
fn ui_and_live_dom_morphing_preserve_focus_and_run_local_state_in_node() {
    let script = r#"
// Minimal in-memory DOM sufficient to test DOM morphing, focus preservation,
// keyed reuse, and declarative data-state/data-show/data-text/data-class/data-bind/data-sync-url.
class ClassList {
  constructor(el) { this.el = el; this.set = new Set((el.getAttribute('class') || '').split(/\s+/).filter(Boolean)); }
  toggle(c, force) {
    const on = force === undefined ? !this.set.has(c) : !!force;
    if (on) this.set.add(c); else this.set.delete(c);
    this.el.setAttribute('class', [...this.set].join(' '));
  }
  contains(c) { return this.set.has(c); }
}
class Node {
  constructor(nodeType, nodeName, nodeValue = null) {
    this.nodeType = nodeType; this.nodeName = nodeName; this.tagName = nodeType === 1 ? nodeName : undefined;
    this.nodeValue = nodeValue; this.childNodes = []; this.parentNode = null;
    this._attrs = new Map(); this.hidden = false; this.value = ''; this.checked = false; this.type = '';
    if (nodeType === 1) this.classList = new ClassList(this);
  }
  get id() { return this._attrs.get('id') || ''; }
  get attributes() { return [...this._attrs.entries()].map(([name, value]) => ({ name, value })); }
  getAttribute(n) { return this._attrs.has(n) ? this._attrs.get(n) : null; }
  hasAttribute(n) { return this._attrs.has(n); }
  setAttribute(n, v) {
    this._attrs.set(n, String(v));
    if (n === 'value') this.value = String(v);
    if (n === 'type') this.type = String(v);
    if (n === 'class' && this.classList) this.classList.set = new Set(String(v).split(/\s+/).filter(Boolean));
  }
  removeAttribute(n) { this._attrs.delete(n); }
  get textContent() { return this.nodeType === 3 ? this.nodeValue : this.childNodes.map(c => c.textContent).join(''); }
  set textContent(t) { this.childNodes = [new Node(3, '#text', String(t))]; this.childNodes[0].parentNode = this; }
  get lastChild() { return this.childNodes[this.childNodes.length - 1] || null; }
  appendChild(c) { if (c.parentNode) c.remove(); c.parentNode = this; this.childNodes.push(c); return c; }
  insertBefore(c, ref) {
    if (c.parentNode) c.remove();
    c.parentNode = this;
    const idx = ref ? this.childNodes.indexOf(ref) : -1;
    if (idx < 0) this.childNodes.push(c); else this.childNodes.splice(idx, 0, c);
    return c;
  }
  remove() { if (!this.parentNode) return; const i = this.parentNode.childNodes.indexOf(this); if (i >= 0) this.parentNode.childNodes.splice(i, 1); this.parentNode = null; }
  replaceWith(n) { if (!this.parentNode) return; this.parentNode.insertBefore(n, this); this.remove(); }
  cloneNode(deep) {
    const c = new Node(this.nodeType, this.nodeName, this.nodeValue);
    for (const [k, v] of this._attrs) c.setAttribute(k, v);
    c.value = this.value; c.checked = this.checked; c.hidden = this.hidden;
    if (deep) for (const ch of this.childNodes) c.appendChild(ch.cloneNode(true));
    return c;
  }
  matches(sel) {
    if (this.nodeType !== 1) return false;
    if (sel === '*') return true;
    return sel.split(',').some(part => {
      part = part.trim();
      if (part.startsWith('#')) return this.id === part.slice(1);
      if (part.startsWith('[') && part.endsWith(']')) {
        const attr = part.slice(1, -1).replace(/\\/g, '');
        return this.hasAttribute(attr);
      }
      return this.tagName === part.toUpperCase();
    });
  }
  closest(sel) { let cur = this; while (cur) { if (cur.matches && cur.matches(sel)) return cur; cur = cur.parentNode; } return null; }
  querySelectorAll(sel) {
    const out = [];
    const walk = n => { for (const c of n.childNodes) { if (c.nodeType === 1) { if (c.matches(sel)) out.push(c); walk(c); } } };
    walk(this);
    return out;
  }
  querySelector(sel) { return this.querySelectorAll(sel)[0] || null; }
}
const el = (tag, attrs = {}, children = []) => {
  const n = new Node(1, tag.toUpperCase());
  for (const [k, v] of Object.entries(attrs)) n.setAttribute(k, v);
  for (const c of children) n.appendChild(typeof c === 'string' ? new Node(3, '#text', c) : c);
  return n;
};

const listeners = {};
const root = el('div', { 'data-state': '{"tab":"all","count":1,"open":false}', 'data-sync-url': 'tab' }, [
  el('button', { id: 'btn-open', 'data-on:click': "tab='open'; count++; !open" }, ['Open']),
  el('button', { id: 'btn-radix', 'data-state': 'open', 'data-on:click': "tab='radix'" }, ['Radix']),
  el('span', { id: 'cnt', 'data-text': 'count' }, ['']),
  el('div', { id: 'panel', 'data-show': 'open', 'data-class:active': "tab=='open'" }, ['Panel']),
  el('input', { id: 'search', 'data-bind': 'tab' }, []),
]);
const listA = el('ul', { id: 'list' }, [
  el('li', { 'data-key': 'a' }, [el('input', { id: 'inp-a', value: 'typed-by-user' })]),
  el('li', { 'data-key': 'b' }, ['B-old']),
]);
const docBody = el('body', {}, [root, listA]);
const historyCalls = [];
globalThis.window = globalThis;
globalThis.location = { href: 'http://localhost/items?tab=init', origin: 'http://localhost', pathname: '/items', search: '?tab=init', hash: '' };
globalThis.history = {
  replaceState: (_s, _t, u) => { historyCalls.push(u); const parsed = new URL(u, 'http://localhost'); globalThis.location.search = parsed.search; globalThis.location.href = parsed.href; },
  pushState: (_s, _t, u) => historyCalls.push(u),
};
globalThis.document = {
  readyState: 'complete',
  activeElement: null,
  body: docBody,
  addEventListener: (ev, fn) => { (listeners[ev] ||= []).push(fn); },
  querySelectorAll: sel => docBody.querySelectorAll(sel),
  querySelector: sel => docBody.querySelector(sel),
  getElementById: id => docBody.querySelector('#' + id),
};

eval(process.env.UI_JS);

// 1. Initial hydration from URL (?tab=init) + data-text + data-show
const cnt = document.getElementById('cnt');
const panel = document.getElementById('panel');
const search = document.getElementById('search');
if (cnt.textContent !== '1') throw new Error('expected count 1, got ' + cnt.textContent);
if (panel.hidden !== true) throw new Error('panel should start hidden');
if (search.value !== 'init') throw new Error('expected URL hydration tab=init, got ' + search.value);

// 2. Click data-on:click -> mutates tab, increments count, toggles open, updates class + URL
const btn = document.getElementById('btn-open');
for (const fn of listeners.click) fn({ target: btn, preventDefault() {} });
if (cnt.textContent !== '2') throw new Error('expected count 2, got ' + cnt.textContent);
if (panel.hidden !== false) throw new Error('panel should be visible');
if (!panel.classList.contains('active')) throw new Error('panel should have class active');
if (!historyCalls.some(u => u.includes('tab=open'))) throw new Error('expected URL sync tab=open: ' + JSON.stringify(historyCalls));

// 2b. Plain CSS/Radix data-state="open" inside a Kumi data-state root is ignored as a state root
//     so its data-on:click still targets the enclosing Kumi JSON data-state root.
const btnRadix = document.getElementById('btn-radix');
for (const fn of listeners.click) fn({ target: btnRadix, preventDefault() {} });
if (search.value !== 'radix') throw new Error('expected outer Kumi state tab=radix, got ' + search.value);
if (btnRadix.getAttribute('data-state') !== 'open') throw new Error('plain data-state token was mutated');

// 3. DOM morphing preserves focused input and reuses keyed li nodes across reorder!
const inpA = document.getElementById('inp-a');
inpA.value = 'typed-by-user';
document.activeElement = inpA;
const origLiA = listA.childNodes[0];
const origLiB = listA.childNodes[1];
const listB = el('ul', { id: 'list' }, [
  el('li', { 'data-key': 'b' }, ['B-updated']),
  el('li', { 'data-key': 'a' }, [el('input', { id: 'inp-a', value: 'server-reset' })]),
]);
window.__kumi_morph(listA, listB);
if (listA.childNodes[0] !== origLiB) throw new Error('expected keyed node b to be reused in slot 0');
if (listA.childNodes[1] !== origLiA) throw new Error('expected keyed node a to be reused in slot 1');
if (origLiB.textContent !== 'B-updated') throw new Error('expected B-updated, got ' + origLiB.textContent);
if (inpA.value !== 'typed-by-user') throw new Error('focused input was clobbered: ' + inpA.value);

console.log('ok ui+morph');
"#;
    let out = match Command::new("node").args(["-e", script]).env("UI_JS", kumi_rt::ui::UI_JS).output() {
        Ok(o) => o,
        Err(e) => {
            println!("skipped: Node not installed ({e})");
            return;
        }
    };
    assert!(
        out.status.success() && String::from_utf8_lossy(&out.stdout).trim() == "ok ui+morph",
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
}
