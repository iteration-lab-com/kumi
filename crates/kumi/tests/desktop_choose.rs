//! `mode = "choose"` under `[desktop]` and `[mobile]`: the person using the app picks the
//! server. What an address may be, what the page that asks says and does, what a server
//! answers at `/_kumi/app-info`, and what the four projects are generated with.
use crate::capkit;
use crate::tmpkit;
use capkit::{ADA, app, kumi, serve};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// The file the Linux and Windows apps carry, and `kumi desktop` holds `url` to.
#[path = "../templates/desktop/rust/server_origin.rs"]
mod server_origin;
use server_origin::{clean_origin, join_link, on_origin};

/// (what was written, the address the app keeps). The page (JavaScript) and the app itself
/// have the same rule: both are held to this list where a scheme is given.
const ADDRESSES: &[(&str, Option<&str>)] = &[
    ("https://team.example.com", Some("https://team.example.com")),
    ("HTTPS://Team.Example.com/", Some("https://team.example.com")),
    ("https://team.example.com:443", Some("https://team.example.com")),
    ("https://team.example.com:8443", Some("https://team.example.com:8443")),
    ("http://127.0.0.1:81", Some("http://127.0.0.1:81")),
    ("http://localhost", Some("http://localhost")),
    ("http://[::1]:81", Some("http://[::1]:81")),
    ("https://[2001:db8::1]", Some("https://[2001:db8::1]")),
    ("http://team.example.com", None),
    ("http://192.168.1.4:81", None),
    ("http://127.0.0.1.evil.example", None),
    ("http://localhost.evil.example", None),
    ("http://localhost@evil.example", None),
    ("https://user:pass@team.example.com", None),
    ("https://team.example.com:99999", None),
    ("https://", None),
    ("https://[::1", None),
    ("ftp://team.example.com", None),
    ("javascript://team.example.com", None),
    ("file:///etc/passwd", None),
];

#[test]
fn an_address_is_https_or_this_machine() {
    for (text, kept) in ADDRESSES {
        assert_eq!(clean_origin(text).as_deref(), *kept, "{text}");
    }
    // The app takes nothing but an origin: the page has cut the rest off before it asks.
    for text in [
        "https://team.example.com/inbox",
        "https://team.example.com?x=1",
        "https://team.example.com#a",
        "team.example.com",
        "https://a.com:",
        "https://a.com:0",
        "https://ä.example",
    ] {
        assert_eq!(clean_origin(text), None, "{text}");
    }
}

#[test]
fn a_link_names_a_server_only_when_it_is_the_join_link() {
    let yes = |link: &str| join_link(link, "teamroom");
    assert_eq!(yes("teamroom://join?server=https%3A%2F%2Fteam.example.com%3A8443"), Some(Some("https://team.example.com:8443".to_string())));
    assert_eq!(yes("TeamRoom://join/?from=mail&server=https://team.example.com#x"), Some(Some("https://team.example.com".to_string())));
    // The link is one of these, and what it names cannot be used.
    for link in [
        "teamroom://join",
        "teamroom://join?server=",
        "teamroom://join?server=http%3A%2F%2Fteam.example.com",
        "teamroom://join?server=javascript%3Aalert(1)",
        "teamroom://join?server=%zz",
        "teamroom://join?server=%c3",
    ] {
        assert_eq!(yes(link), Some(None), "{link}");
    }
    for link in [
        "teamroom://joined?server=https://a.com",
        "teamroom://rooms/join?server=https://a.com",
        "other://join?server=https://a.com",
        "join?server=https://a.com",
    ] {
        assert_eq!(yes(link), None, "{link}");
    }
}

/// The page an app may be on is known by its whole origin, not by how its address begins.
#[test]
fn an_address_that_begins_like_the_server_is_not_the_server() {
    let at = "https://team.example.com";
    for url in
        ["https://team.example.com", "https://team.example.com/", "https://team.example.com/a?b#c", "https://team.example.com?x", "HTTPS://TEAM.example.com/a"]
    {
        assert!(on_origin(url, at), "{url}");
    }
    for url in [
        "https://team.example.com.evil.example/",
        "https://team.example.com@evil.example/",
        "https://team.example.com:8443/",
        "https://team.example.co",
        "http://team.example.com/",
        "about:blank",
    ] {
        assert!(!on_origin(url, at), "{url}");
    }
    assert!(!on_origin("https://anything.example", ""), "no server yet, so no page of one");
}

const PICKER: &str = include_str!("../templates/picker.html");

/// The page's script on just enough of a browser, driven through what a person does.
#[test]
fn the_page_that_asks_says_what_is_wrong_and_connects_to_the_right_app() {
    let dir = tmpkit::own(std::env::temp_dir().join(format!("kumi-picker-{}", std::process::id())));
    std::fs::create_dir_all(&dir).unwrap();
    let script = PICKER.split("<script>").nth(1).unwrap().split("</script>").next().unwrap();
    let cases: Vec<String> = ADDRESSES.iter().map(|(t, k)| format!("[{t:?},{}]", k.map_or("null".to_string(), |k| format!("{k:?}")))).collect();
    let js = format!(
        r#"
const assert = require('assert');
function open(settings) {{
  const els = {{}}, sent = [];
  const el = id => els[id] || (els[id] = {{ id, value: '', textContent: '', className: '', hidden: true, disabled: false, attrs: {{}}, on: {{}},
    setAttribute(k, v) {{ this.attrs[k] = v }}, removeAttribute(k) {{ delete this.attrs[k] }}, focus() {{}}, addEventListener(n, f) {{ this.on[n] = f }} }});
  const window = {{ ipc: {{ postMessage: m => sent.push(m.split('\t')) }} }};
  const document = {{ getElementById: el, documentElement: {{ classList: {{ add() {{}} }}, style: {{ setProperty() {{}} }} }} }};
  const C = Object.assign({{ id: 'com.example.teamroom', name: 'Team Room', appearance: 'light', value: '', note: '', nonce: 'N', key: 'K', cancel: false, auto: false }}, settings);
  const text = SCRIPT.replace('__KUMI_PICKER__', JSON.stringify(C));
  new Function('window', 'document', 'fetch', text)(window, document, settings.fetch);
  const page = window.__kumiPicker;
  return {{ el, sent, page, type(t) {{ el('server').value = t; el('form').on.submit({{ preventDefault() {{}} }}) }} }};
}}
const SCRIPT = {script:?};
const right = JSON.stringify({{ app_id: 'com.example.teamroom', name: 'Team Room', kumi: '1' }});

let p = open({{}});
for (const [text, kept] of [{cases}]) assert.strictEqual(p.page.normalize(text).origin || null, kept, text);
// What people type: no scheme, a path after it, spaces around it.
for (const [text, kept] of [['team.example.com', 'https://team.example.com'], [' Team.Example.com/inbox?x=1 ', 'https://team.example.com'], ['team.example.com:8443', 'https://team.example.com:8443'],
  ['localhost:81', 'http://localhost:81'], ['127.0.0.1:81/x', 'http://127.0.0.1:81'], ['[::1]:81', 'http://[::1]:81']]) assert.strictEqual(p.page.normalize(text).origin, kept, text);

p.type(''); assert.match(p.el('error').textContent, /Type the address/); assert.deepStrictEqual(p.sent, []);
p.type('http://team.example.com'); assert.match(p.el('error').textContent, /Only https/); assert.deepStrictEqual(p.sent, []);

// Asked first, connected only when it is this app.
const at = 'https://team.example.com';
const said = (status, body) => {{ p = open({{}}); p.type('team.example.com'); assert.deepStrictEqual(p.sent, [['K', 'server_probe', 'N', at]]); p.page.probed(at, status, body); return p }};
for (const [status, body, says] of [
  [0, '', /Could not reach team\.example\.com/],
  [302, '', /sends visitors on/],
  [404, '{{}}', /no Team Room server/],
  [200, '<h1>hi</h1>', /no Team Room server/],
  [200, 'null', /no Team Room server/],
  [200, JSON.stringify({{ app_id: 'com.other', name: 'Other' }}), /runs Other, not Team Room/],
]) {{ p = said(status, body); assert.match(p.el('error').textContent, says); assert.strictEqual(p.sent.length, 1, 'nothing is picked: ' + says); assert.strictEqual(p.el('server').disabled, false) }}
assert.deepStrictEqual(said(200, right).sent[1], ['K', 'server_set', 'N', at]);
assert.deepStrictEqual(said(200, JSON.stringify({{ app_id: 'com.x', ids: ['com.x', 'com.example.teamroom'] }})).sent[1], ['K', 'server_set', 'N', at]);

// An answer for an address that is no longer the one asked about picks nothing.
p = open({{ cancel: true }}); p.type('team.example.com'); p.el('cancel').on.click(); p.page.probed(at, 200, right);
assert.deepStrictEqual(p.sent.map(m => m[1]), ['server_probe', 'server_cancel']);

// A link fills the address in and waits; a saved server is asked at once.
p = open({{ value: at, note: 'A link asks' }}); assert.strictEqual(p.el('server').value, 'team.example.com'); assert.strictEqual(p.el('note').hidden, false); assert.deepStrictEqual(p.sent, []);
p = open({{ value: at, auto: true }}); assert.deepStrictEqual(p.sent, [['K', 'server_probe', 'N', at]]);

// An app that cannot ask by itself leaves it to the page, which follows no redirect.
const asked = [];
p = open({{ fetch: (u, o) => {{ asked.push([u, o.redirect, o.credentials]); return Promise.resolve({{ type: 'basic', status: 200, text: () => Promise.resolve(right) }}) }} }});
p.type('team.example.com'); p.page.probed(at, -1, '');
setTimeout(() => {{ assert.deepStrictEqual(asked, [[at + '/_kumi/app-info', 'manual', 'omit']]); assert.deepStrictEqual(p.sent[1], ['K', 'server_set', 'N', at]); console.log('ok'); process.exit(0) }}, 50);
"#,
        cases = cases.join(",")
    );
    std::fs::write(dir.join("picker.js"), js).unwrap();
    let Ok(run) = tmpkit::tool("node").arg(dir.join("picker.js")).output() else {
        eprintln!("skipped: node not found (the server picker's script was not run)");
        return;
    };
    assert!(run.status.success(), "{}{}", String::from_utf8_lossy(&run.stdout), String::from_utf8_lossy(&run.stderr));
}

const HOME: &str = "kind = \"page\"\nroute = \"GET /\"\nactor = \"public\"\ntitle = \"Home\"\n\n[input]\n\n[output]\nn = \"int\"\n\n[effects]\nread = []\n\n[[example]]\nname = \"renders\"\ninput = {}\nok = { n = 1 }\n";
const HOME_BODY: &str = "pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {\n    let _ = (cx, input);\n    Ok(Output { n: 1 })\n}\n";

fn room(name: &str, toml: &str) -> PathBuf {
    tmpkit::own(app(
        name,
        &[
            ("kumi.toml", &format!("name = \"team_room\"\n{toml}")),
            ("scripts/home/index/spec.toml", HOME),
            ("scripts/home/index/body.rs", HOME_BODY),
            ("scripts/home/index/view.html", "<h1>Home</h1>\n"),
        ],
    ))
}

#[test]
fn a_server_says_which_app_it_is_when_it_has_apps_to_tell() {
    let version = env!("CARGO_PKG_VERSION");
    let dir = room("info-both", "\n[desktop]\nid = \"com.example.team-room\"\nname = \"Team Room\"\n\n[mobile]\nid = \"com.example.teamroom\"\n");
    let s = serve(&dir, "info-both", &[]);
    let a = s.request("GET", "/_kumi/app-info", &[("origin", "null")], "");
    assert_eq!(a.status, 200, "{a:?}");
    assert_eq!(
        a.body,
        format!(
            "{{\"app_id\":\"com.example.team-room\",\"ids\":[\"com.example.team-room\",\"com.example.teamroom\"],\"name\":\"Team Room\",\"kumi\":\"{version}\"}}"
        )
    );
    assert_eq!(a.header("content-type").map(|t| t.starts_with("application/json")), Some(true), "{}", a.head);
    // The page that asks has no origin; there is nothing here that depends on who asks.
    assert_eq!((a.header("access-control-allow-origin"), a.header("cache-control"), a.header("set-cookie")), (Some("*"), Some("no-store"), None), "{}", a.head);
    // It is read, and nothing else.
    assert_ne!(s.request("POST", "/_kumi/app-info", &[], "").status, 200);
    drop(s);

    // The id `kumi desktop` uses when none is given, and one id once.
    std::fs::write(dir.join("kumi.toml"), "name = \"team_room\"\n[desktop]\nmode = \"choose\"\n[mobile]\nmode = \"choose\"\n").unwrap();
    let s = serve(&dir, "info-default", &[]);
    assert_eq!(
        s.request("GET", "/_kumi/app-info", &[], "").body,
        format!("{{\"app_id\":\"com.example.teamroom\",\"name\":\"Team room\",\"kumi\":\"{version}\"}}")
    );
    drop(s);

    // An app without either has no such address.
    std::fs::write(dir.join("kumi.toml"), "name = \"team_room\"\n").unwrap();
    let s = serve(&dir, "info-none", &[]);
    for who in [("x-none", "1"), ADA] {
        let a = s.request("GET", "/_kumi/app-info", &[who], "");
        assert!(a.status != 200 && !a.body.contains("app_id"), "{a:?}");
    }
}

fn read(dir: &Path, file: &str) -> String {
    std::fs::read_to_string(dir.join(file)).unwrap_or_else(|e| panic!("{file}: {e}"))
}

fn generate(app: &Path, args: [&str; 2]) -> (PathBuf, String) {
    let out = tmpkit::own(std::env::temp_dir().join(format!("kumi-choose-{}-{}-{}", std::process::id(), args[1], app.file_name().unwrap().to_string_lossy())));
    let _ = std::fs::remove_dir_all(&out);
    let (ok, said) = kumi(app, &[args[0], args[1], "--out", out.to_str().unwrap()]);
    assert!(ok, "{said}");
    (out, said)
}

#[test]
fn every_platform_is_generated_with_the_page_that_asks() {
    let table = "mode = \"choose\"\nid = \"com.example.teamroom\"\nname = \"Team Room\"\nscheme = \"teamroom\"\naccent = \"#1F7A4D\"\n";
    let app = room("choose-all", &format!("\n[desktop]\n{table}\n[mobile]\n{table}url = \"https://team.example.com/\"\n"));

    for platform in ["linux", "windows"] {
        let (dir, said) = generate(&app, ["desktop", platform]);
        assert!(said.contains("mode choose"), "{said}");
        let config = read(&dir, "src/generated/config.rs");
        assert!(config.contains("pub const MODE: Mode = Mode::Choose;") && config.contains("pub const BASE_URL: &str = \"\";"), "{config}");
        assert_eq!(read(&dir, "src/generated/picker.html"), PICKER);
        assert!(read(&dir, "src/generated/mod.rs").contains("mod server_pick;"));
        if platform == "linux" {
            let build = read(&dir, "build.sh");
            assert!(
                build.contains("MimeType=x-scheme-handler/teamroom;\nActions=change-server;\n\n[Desktop Action change-server]\n")
                    && build.contains("--change-server\nEOF"),
                "{build}"
            );
        }
    }
    let (mac, _) = generate(&app, ["desktop", "macos"]);
    let (ios, said) = generate(&app, ["mobile", "ios"]);
    assert!(said.contains("server the user picks, https://team.example.com filled in"), "{said}");
    let (android, _) = generate(&app, ["mobile", "android"]);
    let java = "app/src/main/java/com/example/teamroom/generated";
    assert!(read(&mac, "Generated/Config.swift").contains("static let mode = \"choose\""));
    let routes = read(&ios, "App/Generated/Routes.swift");
    assert!(routes.contains("static let choose = true") && routes.contains("static let defaultServer = \"https://team.example.com\""), "{routes}");
    let routes = read(&android, &format!("{java}/Routes.kt"));
    assert!(routes.contains("const val choose: Boolean = true") && routes.contains("ServerChoice.origin.ifEmpty"), "{routes}");
    // The page, whole, inside a literal of each language.
    for (dir, file) in
        [(&mac, "Generated/Shell.swift".to_string()), (&ios, "App/Generated/Shell.swift".to_string()), (&android, format!("{java}/ServerPicker.kt"))]
    {
        let text = read(dir, &file);
        assert!(text.contains(PICKER.trim_end()) && !text.contains("{{PICKER_HTML}}") && !text.contains("{{PACKAGE}}"), "{file}");
    }
    for ends_the_literal in ["\"\"\"", "$", "\\#"] {
        assert!(!PICKER.contains(ends_the_literal), "`{ends_the_literal}` in picker.html means something in Swift or Kotlin");
    }
    // The system itself holds an Android app to https, but for this device.
    let manifest = read(&android, "app/src/main/AndroidManifest.xml");
    assert!(manifest.contains("android:networkSecurityConfig=\"@xml/kumi_network_security\"") && !manifest.contains("usesCleartextTraffic"), "{manifest}");
    assert!(read(&android, "app/src/main/res/xml/kumi_network_security.xml").contains("<base-config cleartextTrafficPermitted=\"false\" />"));
}

#[test]
fn what_choose_may_not_say_has_a_fix() {
    for (table, what) in [("desktop", "macos"), ("mobile", "ios")] {
        for (keys, says, fix) in [
            ("mode = \"pick\"", "unknown mode `pick`", "choose"),
            ("mode = \"choose\"\nurl = \"http://team.example.com\"", "cannot be a server address", "https://"),
            ("mode = \"choose\"\nurl = \"https://team.example.com/app\"", "cannot be a server address", "https://"),
        ] {
            let app = room("choose-bad", &format!("\n[{table}]\n{keys}\n"));
            let (ok, said) = kumi(&app, &[table, what]);
            assert!(!ok && said.contains(&format!("[{table}]")) && said.contains(says) && said.contains("fix:") && said.contains(fix), "{keys}\n{said}");
        }
    }
}

/// The shell a person runs: the Linux project is compiled where WebKitGTK and the crates are
/// (`KUMI_DESKTOP_BUILD=1`: it takes a minute and may download).
#[test]
fn the_linux_shell_compiles() {
    if std::env::var_os("KUMI_DESKTOP_BUILD").is_none() || !cfg!(target_os = "linux") {
        eprintln!("skipped: KUMI_DESKTOP_BUILD is not set (the Linux shell was generated, not compiled)");
        return;
    }
    let app = room("choose-build", "\n[desktop]\nmode = \"choose\"\nscheme = \"teamroom\"\n");
    let (dir, _) = generate(&app, ["desktop", "linux"]);
    let out = Command::new("cargo")
        .args(["build"])
        .env("RUSTFLAGS", "-D warnings")
        .env("CARGO_TARGET_DIR", dir.join("target"))
        .current_dir(&dir)
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
}

/// On macOS, compile both Apple `mode = "choose"` shells (macOS via `build.sh` + Swift 6
/// typecheck, iOS simulator via `xcodebuild` in Swift 5 & Swift 6) with sandboxed pages and
/// optional list page inputs, and verify `Page.match` preserves omitted optional lists as `nil`/`null`.
#[test]
fn apple_choose_shells_compile_in_swift_5_and_6() {
    let table = "mode = \"choose\"\nid = \"com.example.teamroom\"\nname = \"Team Room\"\nscheme = \"teamroom\"\naccent = \"#1F7A4D\"\n";
    let dir = tmpkit::own(app(
        "choose-apple-build",
        &[
            ("kumi.toml", &format!("name = \"team_room\"\n\n[desktop]\n{table}\n[mobile]\n{table}url = \"https://team.example.com/\"\n")),
            (
                "scripts/home/index/spec.toml",
                "kind = \"page\"\nroute = \"GET /\"\nactor = \"public\"\ntitle = \"Home\"\n\n[input]\ntags = { type = \"list:text?\", max_items = 8, max = 32 }\n\n[output]\nn = \"int\"\n\n[effects]\n\n[[example]]\nname = \"renders\"\ninput = {}\nok = { n = 1 }\n",
            ),
            ("scripts/home/index/body.rs", HOME_BODY),
            ("scripts/home/index/view.html", "<h1>Home</h1>\n"),
            (
                "scripts/docs/raw/spec.toml",
                "kind = \"page\"\nroute = \"GET /docs/:id/raw\"\nactor = \"public\"\nsandbox = true\n\n[input]\nid = \"int\"\n\n[output]\nid = \"int\"\n\n[effects]\n\n[[example]]\nname = \"shows\"\ninput = { id = 1 }\nok = { id = 1 }\n",
            ),
            ("scripts/docs/raw/body.rs", "pub fn run(_cx: &mut Cx, input: Input) -> Result<Output, Error> {\n    Ok(Output { id: input.id })\n}\n"),
            ("scripts/docs/raw/view.html", "<p>{{ id }}</p>\n"),
        ],
    ));
    let (mac, _) = generate(&dir, ["desktop", "macos"]);
    let (ios, _) = generate(&dir, ["mobile", "ios"]);
    let (android, _) = generate(&dir, ["mobile", "android"]);

    // Optional list inputs stay nil/null in Page.match (matching AppConfig.start), and macOS choose defaults to server.invalid.
    assert!(read(&mac, "Generated/Routes.swift").contains("HomeIndexInput(tags: nil)"));
    assert!(read(&ios, "App/Generated/Routes.swift").contains("HomeIndexInput(tags: nil)"));
    assert!(read(&android, "app/src/main/java/com/example/teamroom/generated/Routes.kt").contains("HomeIndexInput(tags = null)"));
    assert!(read(&mac, "Generated/Shell.swift").contains("ServerChoice.saved ?? \"https://server.invalid\""));

    if !cfg!(target_os = "macos") {
        eprintln!("skipped: not running on macOS (Apple mode = \"choose\" Swift compilation skipped)");
        return;
    }

    let build = Command::new("bash").arg(mac.join("build.sh")).arg("--debug").current_dir(&mac).output().expect("run macOS build.sh");
    let combined = format!("{}{}", String::from_utf8_lossy(&build.stdout), String::from_utf8_lossy(&build.stderr));
    assert!(build.status.success(), "macOS mode=choose build.sh failed:\n{combined}");
    let warnings: Vec<&str> = combined.lines().filter(|l| l.contains(".swift:") && l.contains("warning:")).collect();
    assert!(warnings.is_empty(), "macOS mode=choose build.sh emitted Swift warnings:\n{}", warnings.join("\n"));

    let swift6 = Command::new("swiftc")
        .args([
            "-swift-version",
            "6",
            "-parse-as-library",
            "-typecheck",
            "-target",
            if cfg!(target_arch = "aarch64") { "arm64-apple-macos13.0" } else { "x86_64-apple-macos13.0" },
            "-framework",
            "Cocoa",
            "-framework",
            "WebKit",
            "-framework",
            "UserNotifications",
            "-framework",
            "Security",
            "Generated/Config.swift",
            "Generated/Routes.swift",
            "Generated/Client.swift",
            "Generated/Bridge.swift",
            "Generated/Shell.swift",
            "Menus.swift",
            "App.swift",
        ])
        .current_dir(&mac)
        .output()
        .expect("run swiftc -swift-version 6");
    let s6 = format!("{}{}", String::from_utf8_lossy(&swift6.stdout), String::from_utf8_lossy(&swift6.stderr));
    assert!(swift6.status.success(), "macOS mode=choose failed Swift 6 typecheck:\n{s6}");
    let s6_warnings: Vec<&str> = s6.lines().filter(|l| l.contains(".swift:") && l.contains("warning:")).collect();
    assert!(s6_warnings.is_empty(), "macOS mode=choose Swift 6 emitted warnings:\n{}", s6_warnings.join("\n"));

    if Command::new("xcodebuild").arg("-showsdks").output().is_ok_and(|o| o.status.success() && String::from_utf8_lossy(&o.stdout).contains("iphonesimulator"))
    {
        for swift_ver in ["5.0", "6.0"] {
            let derived = tmpkit::own(std::env::temp_dir().join(format!("kumi-choose-ios-{}-{swift_ver}", std::process::id())));
            let _ = std::fs::remove_dir_all(&derived);
            let out = Command::new("xcodebuild")
                .args([
                    "-project",
                    "TeamRoom.xcodeproj",
                    "-scheme",
                    "TeamRoom",
                    "-sdk",
                    "iphonesimulator",
                    "-configuration",
                    "Debug",
                    "-destination",
                    "generic/platform=iOS Simulator",
                    "-derivedDataPath",
                    derived.to_str().unwrap(),
                    "-jobs",
                    "4",
                    "CODE_SIGNING_ALLOWED=NO",
                    &format!("SWIFT_VERSION={swift_ver}"),
                    "build",
                ])
                .current_dir(&ios)
                .output()
                .expect("run xcodebuild");
            let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
            assert!(
                out.status.success() && text.contains("** BUILD SUCCEEDED **"),
                "iOS mode=choose (Swift {swift_ver}) failed:\n{}",
                &text[text.len().saturating_sub(3000)..]
            );
            let warns: Vec<&str> = text.lines().filter(|l| l.contains(".swift:") && l.contains("warning:")).collect();
            assert!(warns.is_empty(), "iOS mode=choose (Swift {swift_ver}) emitted Swift warnings:\n{}", warns.join("\n"));
            let _ = std::fs::remove_dir_all(&derived);
        }
    }
}
