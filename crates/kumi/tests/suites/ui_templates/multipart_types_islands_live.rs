//! Regression tests for:
//! 1. `multipart/form-data` text fields on non-file actions (e.g. `fetch(url, { body: new FormData(form) })`).
//! 2. `#[derive(Default)]` on `[types.*]` structs (including `types.toml`, `Date`/`DateTime`, nested types)
//!    and struct update syntax (`..Default::default()`) in both compiled tests and the interpreter.
//! 3. Bundling sibling `*.worklet.ts` / `*.worker.ts` modules beside `island.ts` (`#kumi-island-assets` + `IslandAssets`).
//! 4. Live page + `[data-island]` preservation + `kumi:live` `detail.props`, plus `<fieldset data-show>` disabling & radio `data-bind`.
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

fn kumi_bin() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_kumi"))
}

fn temp_dir(tag: &str) -> PathBuf {
    static N: AtomicUsize = AtomicUsize::new(0);
    let id = N.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("kumi-mtil-{tag}-{}-{id}", std::process::id()));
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

fn free_port() -> u16 {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    l.local_addr().unwrap().port()
}

fn raw_http(port: u16, req: &str) -> String {
    let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    s.write_all(req.as_bytes()).unwrap();
    let mut buf = Vec::new();
    let _ = s.read_to_end(&mut buf);
    String::from_utf8_lossy(&buf).into_owned()
}

struct Kill(Child);
impl Drop for Kill {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn wait_ready(port: u16, child: &mut Child) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline {
        if let Ok(Some(st)) = child.try_wait() {
            panic!("server exited early with {st}");
        }
        if TcpStream::connect(("127.0.0.1", port)).is_ok() {
            return;
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    panic!("server on port {port} never became ready");
}

#[test]
fn multipart_text_action_and_default_shared_types_work_in_both_engines() {
    let dir = temp_dir("multipart-defaults");
    write_file(
        &dir,
        "kumi.toml",
        r#"name = "voicedemo"
"#,
    );
    write_file(&dir, "schema.sql", "CREATE TABLE logs (id INTEGER PRIMARY KEY AUTOINCREMENT, voice TEXT NOT NULL, text TEXT NOT NULL);\n");
    write_file(
        &dir,
        "types.toml",
        r#"[VoiceConfig]
voice = { type = "text", min = 1, max = 40 }
speed = { type = "float?", min = 0.5, max = 2.0 }
tag = { type = "text?", max = 40 }
created_on = { type = "date?" }
"#,
    );
    write_file(
        &dir,
        "scripts/voice/speak/spec.toml",
        r#"kind = "action"
route = "POST /speak"
actor = "public"

[input]
voice = { type = "text", min = 1, max = 40 }
text = { type = "text", min = 1, max = 200 }

[output]
config = "VoiceConfig"
echo = "text"

[effects]
write = ["logs"]

[query.insert_log]
sql = "INSERT INTO logs (voice, text) VALUES (:voice, :text)"
args = { voice = "text", text = "text" }
returns = "exec"

[[example]]
name = "builds shared type with Default::default()"
input = { voice = "alice", text = "hello" }
ok = { echo = "alice:hello", config = { voice = "alice" } }
"#,
    );
    write_file(
        &dir,
        "scripts/voice/speak/body.rs",
        r#"pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    cx.db.insert_log(&input.voice, &input.text)?;
    let config = VoiceConfig {
        voice: input.voice.clone(),
        ..Default::default()
    };
    let _empty = VoiceConfig::default();
    Ok(Output {
        config,
        echo: format!("{}:{}", input.voice, input.text),
    })
}
"#,
    );

    // 1. Both compiled tests and interpreter engines agree with zero diffs.
    let engines = Command::new(kumi_bin()).args(["engines", "--json"]).current_dir(&dir).output().unwrap();
    assert!(engines.status.success(), "{}{}", String::from_utf8_lossy(&engines.stdout), String::from_utf8_lossy(&engines.stderr));
    let out_json = String::from_utf8_lossy(&engines.stdout);
    assert!(out_json.contains("\"different\":[]"), "{out_json}");
    assert!(out_json.contains("\"not_run\":[]"), "{out_json}");

    // 2. Build the server (note: NO [files] section!) and POST multipart/form-data (new FormData(form)).
    let build = Command::new(kumi_bin()).args(["build"]).current_dir(&dir).output().unwrap();
    assert!(build.status.success(), "{}{}", String::from_utf8_lossy(&build.stdout), String::from_utf8_lossy(&build.stderr));

    let port = free_port();
    let bin = dir.join(".kumi/dev/voicedemo");
    let db = dir.join("live.db");
    let mut child = Kill(
        Command::new(&bin)
            .env("KUMI_ADDR", format!("127.0.0.1:{port}"))
            .env("KUMI_DB", &db)
            .env("KUMI_DEV", "1")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap(),
    );
    wait_ready(port, &mut child.0);

    let boundary = "----WebKitFormBoundaryVoiceLab";
    let body = format!(
        "--{boundary}\r\nContent-Disposition: form-data; name=\"voice\"\r\n\r\nalice\r\n--{boundary}\r\nContent-Disposition: form-data; name=\"text\"\r\n\r\ntalk to it\r\n--{boundary}--\r\n"
    );
    let req = format!(
        "POST /speak HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nAccept: application/json\r\nContent-Type: multipart/form-data; boundary={boundary}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let resp = raw_http(port, &req);
    assert!(resp.starts_with("HTTP/1.1 200"), "expected 200 for multipart text FormData post, got:\n{resp}");
    assert!(resp.contains("\"echo\":\"alice:talk to it\""), "{resp}");
    assert!(resp.contains("\"voice\":\"alice\""), "{resp}");

    // Missing boundary gives 400 (never misleading "voice: is required").
    let bad_req = format!(
        "POST /speak HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nAccept: application/json\r\nContent-Type: multipart/form-data\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let bad_resp = raw_http(port, &bad_req);
    assert!(bad_resp.starts_with("HTTP/1.1 400"), "expected 400 for missing boundary, got:\n{bad_resp}");
    assert!(!bad_resp.contains("is required"), "{bad_resp}");

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn island_bundles_sibling_worklet_and_worker_modules_and_types() {
    let dir = temp_dir("island-worklet");
    write_file(
        &dir,
        "kumi.toml",
        r#"name = "audiodemo"
"#,
    );
    write_file(&dir, "schema.sql", "CREATE TABLE items (id INTEGER PRIMARY KEY);\n");
    write_file(
        &dir,
        "scripts/lab/talk/spec.toml",
        r#"kind = "page"
route = "GET /talk"
actor = "public"
title = "Talk"

[output]
room = "text"

[[example]]
name = "renders page with worklet assets"
input = {}
ok = { room = "main" }
html_contains = ["id=\"kumi-island-assets\"", "\"pcm.worklet\"", "\"sync.worker\""]
"#,
    );
    write_file(
        &dir,
        "scripts/lab/talk/body.rs",
        r#"pub fn run(_cx: &mut Cx, _input: Input) -> Result<Output, Error> {
    Ok(Output { room: "main".to_string() })
}
"#,
    );
    write_file(&dir, "scripts/lab/talk/view.html", "<div data-island>talk: {{ room }}</div>\n");
    write_file(&dir, "scripts/lab/talk/pcm.worklet.ts", "export const sampleRateHz: number = 16000;\nconsole.log('worklet-ready', sampleRateHz);\n");
    write_file(&dir, "scripts/lab/talk/sync.worker.ts", "const label: string = 'worker-ready';\nconsole.log(label);\n");
    write_file(
        &dir,
        "scripts/lab/talk/island.ts",
        r#"import type { Props, IslandAssets } from "../../../.kumi/islands/lab_talk.props";
export function mount(root: Element, props: Props, assets: IslandAssets) {
  root.setAttribute("data-room", props.room);
  root.setAttribute("data-worklet", assets["pcm.worklet"]);
  root.setAttribute("data-worker", assets["sync.worker"]);
}
"#,
    );

    let check = Command::new(kumi_bin()).args(["check"]).current_dir(&dir).output().unwrap();
    assert!(check.status.success(), "{}{}", String::from_utf8_lossy(&check.stdout), String::from_utf8_lossy(&check.stderr));

    // Verify generated .props.d.ts declares typed IslandAssets.
    let dts = std::fs::read_to_string(dir.join(".kumi/islands/lab_talk.props.d.ts")).unwrap();
    assert!(dts.contains("export interface IslandAssets"), "{dts}");
    assert!(dts.contains("\"pcm.worklet\": string;"), "{dts}");
    assert!(dts.contains("\"sync.worker\": string;"), "{dts}");

    // Verify both compiled and interpreter engines pass and match.
    let engines = Command::new(kumi_bin()).args(["engines", "--json"]).current_dir(&dir).output().unwrap();
    assert!(engines.status.success(), "{}{}", String::from_utf8_lossy(&engines.stdout), String::from_utf8_lossy(&engines.stderr));
    let out_json = String::from_utf8_lossy(&engines.stdout);
    assert!(out_json.contains("\"different\":[]"), "{out_json}");
    assert!(out_json.contains("\"not_run\":[]"), "{out_json}");

    // Verify the compiled server serves the bundled worklet file at the URL advertised in #kumi-island-assets.
    let build = Command::new(kumi_bin()).args(["build"]).current_dir(&dir).output().unwrap();
    assert!(build.status.success(), "{}{}", String::from_utf8_lossy(&build.stdout), String::from_utf8_lossy(&build.stderr));

    let port = free_port();
    let bin = dir.join(".kumi/dev/audiodemo");
    let db = dir.join("live.db");
    let mut child = Kill(
        Command::new(&bin)
            .env("KUMI_ADDR", format!("127.0.0.1:{port}"))
            .env("KUMI_DB", &db)
            .env("KUMI_DEV", "1")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap(),
    );
    wait_ready(port, &mut child.0);

    let page = raw_http(port, &format!("GET /talk HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nAccept: text/html\r\nConnection: close\r\n\r\n"));
    assert!(page.starts_with("HTTP/1.1 200"), "{page}");
    let marker = "id=\"kumi-island-assets\">";
    let start = page.find(marker).expect("island assets script tag") + marker.len();
    let end = page[start..].find("</script>").unwrap() + start;
    let assets_raw = &page[start..end];
    let parsed = kumi_rt::json::parse(assets_raw).expect("valid assets json");
    let worklet_url = parsed.get("pcm.worklet").and_then(|v| v.as_str()).expect("pcm.worklet url");
    assert!(worklet_url.starts_with("/_kumi/islands/lab_talk_pcm_worklet."), "{worklet_url}");

    let js = raw_http(port, &format!("GET {worklet_url} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n"));
    assert!(js.starts_with("HTTP/1.1 200"), "{js}");
    assert!(js.to_ascii_lowercase().contains("content-type: text/javascript"), "{js}");
    assert!(js.contains("worklet-ready"), "{js}");

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn live_js_preserves_island_and_delivers_props_and_ui_js_disables_hidden_fieldset() {
    assert!(kumi_rt::live::LIVE_JS.len() < 4096, "LIVE_JS must remain under 4096 bytes (got {})", kumi_rt::live::LIVE_JS.len());

    const SCRIPT: &str = r#"
const assert = require('assert');

// 1. LIVE_JS: preserves [data-island] and delivers refreshed #kumi-island-props on kumi:live
class FakeNode {
  constructor(tag, attrs = {}, children = [], text = null) {
    this.nodeType = tag ? 1 : 3;
    this.tagName = tag || undefined;
    this.nodeName = tag || '#text';
    this.attrs = new Map(Object.entries(attrs));
    this.id = attrs.id || '';
    this.childNodes = children;
    this.nodeValue = text;
    this._innerHTML = '';
    this.morphed = false;
  }
  get attributes() { return [...this.attrs.entries()].map(([name, value]) => ({ name, value })); }
  getAttribute(k) { return this.attrs.has(k) ? this.attrs.get(k) : null; }
  setAttribute(k, v) { this.attrs.set(k, v); this.morphed = true; }
  removeAttribute(k) { this.attrs.delete(k); this.morphed = true; }
  matches(sel) { return sel.split(',').some(s => this.attrs.has(s.trim().slice(1, -1))); }
  cloneNode() { return new FakeNode(this.tagName, Object.fromEntries(this.attrs), this.childNodes.map(c => c.cloneNode()), this.nodeValue); }
  insertBefore(n, ref) { const i = ref ? this.childNodes.indexOf(ref) : -1; if (i >= 0) this.childNodes.splice(i, 0, n); else this.childNodes.push(n); }
  get lastChild() { return this.childNodes[this.childNodes.length - 1]; }
  remove() {}
  get innerHTML() { return this._innerHTML; }
  set innerHTML(v) { this._innerHTML = v; }
}

const islandNode = new FakeNode('DIV', { 'data-island': '' }, [new FakeNode(null, {}, [], 'client-owned')]);
const statusNode = new FakeNode('P', { id: 'status' }, [new FakeNode(null, {}, [], 'old')]);
const liveRoot = new FakeNode('MAIN', { 'data-live': '' }, [statusNode, islandNode]);
liveRoot._innerHTML = 'v1';
const propsScript = { textContent: '{"turn":1}' };
const liveEvents = [];

globalThis.CustomEvent = class { constructor(type, init) { this.type = type; this.bubbles = !!init?.bubbles; this.detail = init?.detail; } };
globalThis.document = {
  title: 'Talk',
  activeElement: null,
  querySelector: (s) => s === '[data-live]' ? liveRoot : s === '#kumi-island-props' ? propsScript : null,
  dispatchEvent: (ev) => liveEvents.push(ev),
};
globalThis.location = { pathname: '/talk', search: '' };
globalThis.DOMParser = class {
  parseFromString(html) {
    const m = JSON.parse(html);
    const nextIsland = new FakeNode('DIV', { 'data-island': '' }, [new FakeNode(null, {}, [], 'server-reset')]);
    const nextStatus = new FakeNode('P', { id: 'status' }, [new FakeNode(null, {}, [], m.status)]);
    const nextLive = new FakeNode('MAIN', { 'data-live': '' }, [nextStatus, nextIsland]);
    nextLive._innerHTML = m.html;
    return {
      title: 'Talk',
      querySelector: (s) => s === '[data-live]' ? nextLive : s === '#kumi-island-props' ? { textContent: m.props } : null,
    };
  }
};
let src;
globalThis.EventSource = class { constructor() { this.handlers = {}; src = this; } addEventListener(k, f) { this.handlers[k] = f; } };
globalThis.fetch = () => new Promise(() => {});

eval(process.env.LIVE_JS);

// Push 1: DOM changes + island props change -> status updates, island DOM stays untouched, event carries parsed props.
src.handlers.html({ data: JSON.stringify({ html: 'v2', status: 'live', props: '{"turn":2}' }) });
assert.strictEqual(statusNode.childNodes[0].nodeValue, 'live');
assert.strictEqual(islandNode.childNodes[0].nodeValue, 'client-owned', 'data-island subtree must not be morphed');
assert.strictEqual(propsScript.textContent, '{"turn":2}');
assert.strictEqual(liveEvents.length, 1);
assert.strictEqual(liveEvents[0].bubbles, true);
assert.deepStrictEqual(liveEvents[0].detail.props, { turn: 2 });

// Push 2: Only #kumi-island-props changes (HTML identical) -> kumi:live STILL fires with fresh props!
liveRoot._innerHTML = 'v2';
src.handlers.html({ data: JSON.stringify({ html: 'v2', status: 'live', props: '{"turn":3}' }) });
assert.strictEqual(propsScript.textContent, '{"turn":3}');
assert.strictEqual(liveEvents.length, 2);
assert.deepStrictEqual(liveEvents[1].detail.props, { turn: 3 });

// 2. UI_JS: <fieldset data-show="..."> toggles disabled alongside hidden, and radio data-bind syncs state.
const listeners = {};
const makeEl = (tag, attrs = {}, extra = {}) => Object.assign({
  nodeType: 1, tagName: tag, attrs: new Map(Object.entries(attrs)),
  hidden: false, disabled: false, checked: false, value: attrs.value || '', type: attrs.type || '',
  attributes: [], classList: { toggle() {} },
  getAttribute(k) { return this.attrs.has(k) ? this.attrs.get(k) : null; },
  hasAttribute(k) { return this.attrs.has(k); },
  closest(sel) { return sel === '[data-state]' ? formRoot : null; },
  querySelectorAll() { return []; },
}, extra);

const radioA = makeEl('INPUT', { type: 'radio', name: 'mode', value: 'a', 'data-bind': 'mode' });
const radioB = makeEl('INPUT', { type: 'radio', name: 'mode', value: 'b', 'data-bind': 'mode' });
const fsA = makeEl('FIELDSET', { 'data-show': "mode == 'a'" });
const fsB = makeEl('FIELDSET', { 'data-show': "mode == 'b'" });
const formRoot = makeEl('DIV', { 'data-state': '{"mode":"a"}' }, {
  querySelectorAll: (s) => s.includes('data-show') ? [radioA, radioB, fsA, fsB] : [],
});
for (const child of [radioA, radioB, fsA, fsB]) child.parentNode = formRoot;

globalThis.window = { addEventListener() {} };
globalThis.document = {
  readyState: 'complete',
  activeElement: null,
  querySelector: () => null,
  querySelectorAll: (s) => s === '[data-state]' ? [formRoot] : [],
  addEventListener: (k, f) => { listeners[k] = f; },
};

eval(process.env.UI_JS);

assert.strictEqual(radioA.checked, true);
assert.strictEqual(radioB.checked, false);
assert.strictEqual(fsA.hidden, false);
assert.strictEqual(fsA.disabled, false);
assert.strictEqual(fsB.hidden, true);
assert.strictEqual(fsB.disabled, true, 'hidden fieldset must be disabled so its inputs do not submit');

// Switch to radio B
radioA.checked = false;
radioB.checked = true;
listeners.change({ target: radioB });
assert.strictEqual(fsA.hidden, true);
assert.strictEqual(fsA.disabled, true);
assert.strictEqual(fsB.hidden, false);
assert.strictEqual(fsB.disabled, false);
console.log('ok');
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
