//! The native desktop app projects (`kumi desktop macos|linux|windows|build|dev`):
//! what is generated, what a second run keeps, what `[desktop]` in kumi.toml may say,
//! how the embedded server's desktop token and stdin watchdog behave, and a real
//! `swiftc` build of the macOS `.app` bundle when running on macOS.
use crate::tmpkit;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

fn say(line: &str) {
    let _ = writeln!(std::io::stderr(), "desktop: {line}");
}

fn example() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/invoicing").canonicalize().unwrap()
}

fn kumi(args: &[&str]) -> (bool, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_kumi")).args(args).output().expect("run kumi");
    (out.status.success(), format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr)))
}

fn folder(name: &str) -> PathBuf {
    let dir = tmpkit::own(std::env::temp_dir().join(format!("kumi-desktop-{}-{name}", std::process::id())));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn copy(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for e in std::fs::read_dir(from).unwrap().flatten() {
        let (p, name) = (e.path(), e.file_name());
        if name.to_string_lossy().starts_with('.') || name == "mobile" || name == "desktop" || name == "clients" {
            continue;
        }
        match p.is_dir() {
            true => copy(&p, &to.join(&name)),
            false => drop(std::fs::copy(&p, to.join(&name)).unwrap()),
        }
    }
}

fn files(dir: &Path) -> Vec<(String, Vec<u8>)> {
    fn walk(root: &Path, dir: &Path, out: &mut Vec<(String, Vec<u8>)>) {
        let mut entries: Vec<PathBuf> = std::fs::read_dir(dir).unwrap().flatten().map(|e| e.path()).collect();
        entries.sort();
        for p in entries {
            match p.is_dir() {
                true => walk(root, &p, out),
                false => out.push((p.strip_prefix(root).unwrap().to_string_lossy().replace('\\', "/"), std::fs::read(&p).unwrap())),
            }
        }
    }
    let mut out = Vec::new();
    walk(dir, dir, &mut out);
    out
}

fn generate(platform: &str, app: &Path, out: &Path) -> String {
    let (ok, text) = kumi(&["desktop", platform, "--dir", app.to_str().unwrap(), "--out", out.to_str().unwrap()]);
    assert!(ok && text.contains("kumi desktop: wrote"), "{text}");
    text
}

fn app_with_desktop(name: &str, desktop: &str) -> PathBuf {
    let dir = folder(name);
    copy(&example(), &dir);
    let mut toml = std::fs::read_to_string(dir.join("kumi.toml")).unwrap();
    toml.push('\n');
    toml.push_str(desktop);
    toml.push('\n');
    std::fs::write(dir.join("kumi.toml"), toml).unwrap();
    dir
}

#[test]
fn macos_project_is_deterministic_complete_and_preserves_author_files() {
    let app = app_with_desktop(
        "mac-cfg",
        r##"[desktop]
name = "Invoicing Studio"
id = "com.example.invoicingstudio"
mode = "local"
width = 1360
height = 860
min_width = 720
min_height = 520
titlebar = "inset"
tray = true
scheme = "invoicing"
accent = "#2F6FED"
appearance = "system"
shortcuts = [
    { key = "cmd+k", event = "kumi:palette", label = "Command Palette" },
    { key = "cmd+1", page = "invoices/list", label = "Invoices" },
]"##,
    );
    let (a, b) = (folder("mac-a"), folder("mac-b"));
    let said = generate("macos", &app, &a);
    assert!(said.contains("Invoicing Studio (com.example.invoicingstudio)") && said.contains("mode local, 1360x860"), "{said}");
    generate("macos", &app, &b);
    assert!(files(&a) == files(&b), "two runs over the same app differ");

    let names: Vec<String> = files(&a).into_iter().map(|(n, _)| n).collect();
    assert_eq!(
        names,
        [
            "App.swift",
            "Generated/Bridge.swift",
            "Generated/Client.swift",
            "Generated/Config.swift",
            "Generated/Routes.swift",
            "Generated/Shell.swift",
            "Info.plist",
            "Menus.swift",
            "build.sh",
        ]
    );
    for (name, bytes) in files(&a) {
        let text = String::from_utf8(bytes).unwrap();
        for ph in ["{{TARGET}}", "{{DISPLAY}}", "{{BUNDLE}}", "{{URL_TYPES}}"] {
            assert!(!text.contains(ph), "{name} still holds placeholder {ph}");
        }
    }
    let cfg = std::fs::read_to_string(a.join("Generated/Config.swift")).unwrap();
    for part in [
        r#"static let name = "Invoicing Studio""#,
        r#"static let id = "com.example.invoicingstudio""#,
        r#"static let mode = "local""#,
        "static let width = 1360",
        r#"static let titlebar = "inset""#,
        "static let tray = true",
        r#"static let scheme: String? = "invoicing""#,
        r#"DesktopShortcut(label: "Command Palette", modifiers: ["cmd"], key: "k", path: nil, event: "kumi:palette")"#,
    ] {
        assert!(cfg.contains(part), "Config.swift lacks `{part}`:\n{cfg}");
    }
    let plist = std::fs::read_to_string(a.join("Info.plist")).unwrap();
    assert!(plist.contains("<string>invoicing</string>") && plist.contains("<key>CFBundleURLTypes</key>"), "{plist}");

    // Author files stay untouched on re-run; Generated/ files are refreshed.
    std::fs::write(a.join("Menus.swift"), "// custom menus\n").unwrap();
    std::fs::write(a.join("Generated/Config.swift"), "// stale\n").unwrap();
    let again = generate("macos", &app, &a);
    assert!(again.contains("kept as they are (yours): App.swift, Menus.swift, Info.plist, build.sh"), "{again}");
    assert_eq!(std::fs::read_to_string(a.join("Menus.swift")).unwrap(), "// custom menus\n");
    assert_eq!(std::fs::read_to_string(a.join("Generated/Config.swift")).unwrap(), cfg);

    for d in [app, a, b] {
        let _ = std::fs::remove_dir_all(d);
    }
}

#[test]
fn desktop_generates_icons_and_hardened_shells() {
    let app = app_with_desktop(
        "icon-app",
        "[desktop]\nmode = \"local\"\nicon = \"static/icon.png\"\nscheme = \"invoicing\"\nupdate_url = \"https://releases.example.com/latest.json\"\nshortcuts = [{ key = \"cmd+k\", event = \"kumi:palette\" }]\n",
    );
    // Write a valid 64x64 RGBA PNG via pure minimal uncompressed PNG (stored deflate block).
    std::fs::create_dir_all(app.join("static")).unwrap();
    let png = make_test_png_64();
    std::fs::write(app.join("static/icon.png"), &png).unwrap();

    let mac = folder("icon-mac");
    let lin = folder("icon-lin");
    let win = folder("icon-win");
    generate("macos", &app, &mac);
    generate("linux", &app, &lin);
    generate("windows", &app, &win);

    let icns = std::fs::read(mac.join("Resources/AppIcon.icns")).expect("macOS AppIcon.icns");
    assert_eq!(&icns[0..4], b"icns");
    assert!(std::fs::read_to_string(mac.join("Info.plist")).unwrap().contains("<key>CFBundleIconFile</key>"));
    let mac_shell = std::fs::read_to_string(mac.join("Generated/Shell.swift")).unwrap();
    assert!(
        mac_shell.contains("loadWindowFrame")
            && mac_shell.contains("#if DEBUG")
            && mac_shell.contains("Content-Disposition")
            && mac_shell.contains("private(set) var desktopToken"),
        "macOS Shell.swift missing hardened features"
    );
    let mac_bridge = std::fs::read_to_string(mac.join("Generated/Bridge.swift")).unwrap();
    assert!(mac_bridge.contains("readText"), "macOS Bridge.swift missing readText support");
    let mac_build = std::fs::read_to_string(mac.join("build.sh")).unwrap();
    assert!(mac_build.contains(".dSYM"), "macOS build.sh should clean stale dSYM on release");
    assert!(lin.join("icons/256x256.png").exists() && lin.join("icons/512x512.png").exists());
    let lin_shell = std::fs::read_to_string(lin.join("src/generated/shell.rs")).unwrap();
    assert!(
        lin_shell.contains("InstanceLock")
            && lin_shell.contains("load_window_state")
            && lin_shell.contains("native_pick_file")
            && lin_shell.contains("kv_load_json")
            && lin_shell.contains("with_download_started_handler")
            && lin_shell.contains("percent_encode")
            && lin_shell.contains("recv_timeout"),
        "Linux shell.rs missing hardened features"
    );
    let lin_main = std::fs::read_to_string(lin.join("src/main.rs")).unwrap();
    assert!(lin_main.contains("windows_subsystem = \"windows\""), "Rust desktop main.rs missing windows_subsystem");
    let lin_build = std::fs::read_to_string(lin.join("build.sh")).unwrap();
    assert!(
        lin_build.contains("MimeType=x-scheme-handler/invoicing;")
            && lin_build.contains("Icon=com.example.invoicing")
            && lin_build.contains("AppRun")
            && lin_build.contains("CARGO_TARGET_DIR"),
        "Linux build.sh missing AppRun or CARGO_TARGET_DIR"
    );
    let ico = std::fs::read(win.join("app.ico")).expect("Windows app.ico");
    assert_eq!(&ico[0..6], &[0, 0, 1, 0, 3, 0]);

    for d in [app, mac, lin, win] {
        let _ = std::fs::remove_dir_all(d);
    }
}

fn make_test_png_64() -> Vec<u8> {
    let (w, h) = (64u32, 64u32);
    let mut raw = Vec::with_capacity((h as usize) * ((w as usize) * 4 + 1));
    for y in 0..h {
        raw.push(0);
        for x in 0..w {
            raw.extend_from_slice(&[47, (111 + (y as u8 % 32)), (200 + (x as u8 % 32)), 255]);
        }
    }
    let deflated = kumi_rt::gzip::deflate(&raw);
    let mut adler_a = 1u32;
    let mut adler_b = 0u32;
    for &b in &raw {
        adler_a = (adler_a + u32::from(b)) % 65521;
        adler_b = (adler_b + adler_a) % 65521;
    }
    let mut z = Vec::new();
    z.extend_from_slice(&[0x78, 0x9c]);
    z.extend_from_slice(&deflated);
    z.extend_from_slice(&((adler_b << 16) | adler_a).to_be_bytes());
    let mut out = vec![137, 80, 78, 71, 13, 10, 26, 10];
    let chunk = |out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]| {
        out.extend_from_slice(&(data.len() as u32).to_be_bytes());
        let s = out.len();
        out.extend_from_slice(kind);
        out.extend_from_slice(data);
        out.extend_from_slice(&kumi_rt::gzip::crc32(&out[s..]).to_be_bytes());
    };
    let mut ihdr = [0u8; 13];
    ihdr[0..4].copy_from_slice(&w.to_be_bytes());
    ihdr[4..8].copy_from_slice(&h.to_be_bytes());
    ihdr[8] = 8;
    ihdr[9] = 6;
    chunk(&mut out, b"IHDR", &ihdr);
    chunk(&mut out, b"IDAT", &z);
    chunk(&mut out, b"IEND", &[]);
    out
}

#[test]
fn linux_and_windows_projects_generate_cleanly() {
    let app = app_with_desktop("rust-cfg", "[desktop]\nmode = \"remote\"\nurl = \"https://invoicing.example\"\nwidth = 1280\nheight = 820\n");
    for (platform, expected_script) in [("linux", "build.sh"), ("windows", "build.ps1")] {
        let out = folder(&format!("out-{platform}"));
        let said = generate(platform, &app, &out);
        assert!(said.contains("mode remote, 1280x820"), "{said}");
        let names: Vec<String> = files(&out).into_iter().map(|(n, _)| n).collect();
        assert_eq!(
            names,
            [
                "Cargo.toml",
                expected_script,
                "src/generated/config.rs",
                "src/generated/mod.rs",
                "src/generated/picker.html",
                "src/generated/server_origin.rs",
                "src/generated/server_pick.rs",
                "src/generated/shell.rs",
                "src/main.rs",
            ]
        );
        for (name, bytes) in files(&out) {
            let text = String::from_utf8(bytes).unwrap();
            for ph in ["{{PLATFORM}}", "{{CRATE}}", "{{DISPLAY}}", "{{BUNDLE}}", "{{SCHEME_MIME}}", "{{ICON_LINE}}"] {
                assert!(!text.contains(ph), "{name} still holds placeholder {ph}");
            }
        }
        let cfg = std::fs::read_to_string(out.join("src/generated/config.rs")).unwrap();
        assert!(cfg.contains("pub const MODE: Mode = Mode::Remote;") && cfg.contains("https://invoicing.example"), "{cfg}");
        let _ = std::fs::remove_dir_all(out);
    }
    let _ = std::fs::remove_dir_all(app);
}

#[test]
fn desktop_config_validation_gives_actionable_fixes() {
    let out = folder("cfg-out");
    for (desktop, problem, fix) in [
        ("[desktop]\nmode = \"cloud\"", "unknown mode `cloud`", "mode is \"local\""),
        ("[desktop]\nmode = \"remote\"", "`url` is required", "add url ="),
        ("[desktop]\ntitlebar = \"fancy\"", "unknown titlebar `fancy`", "titlebar is"),
        ("[desktop]\nscheme = \"https\"", "cannot be used as a custom URL scheme", "scheme = \"myapp\""),
        ("[desktop]\naccent = \"blue\"", "is not a hex color", "#2F6FED"),
        ("[desktop]\nappearance = \"neon\"", "unknown appearance `neon`", "appearance is"),
        ("[desktop]\nwidth = 100", "`width` (100) must be between", "width = 1200"),
        ("[desktop]\nshortcuts = [{ key = \"k\", event = \"a\" }]", "needs at least one modifier", "cmd+n"),
        ("[desktop]\nshortcuts = [{ key = \"cmd+k\", page = \"invoices/list\", event = \"a\" }]", "must set either `page`, `path`, or `event`", "to navigate"),
        ("[desktop]\nid = \"com.-bad.app\"", "cannot be used across platforms", "hyphens"),
        ("[desktop]\nid = \"com.bad-.app\"", "cannot be used across platforms", "hyphens"),
        ("[desktop]\nmode = \"remote\"\nurl = \"https://app.example.com\"\nstart = \"//evil.com\"", "not a valid relative path", "start ="),
        ("[desktop]\n[desktop.permissions]\nbluetooth = true", "unknown key `bluetooth`", "microphone, camera, screen_capture"),
        ("[desktop]\nunknown_key = true", "unknown key `unknown_key`", "the keys are"),
    ] {
        let app = app_with_desktop("cfg-bad", desktop);
        let (ok, said) = kumi(&["desktop", "macos", "--dir", app.to_str().unwrap(), "--out", out.to_str().unwrap()]);
        assert!(!ok && said.contains("kumi.toml: [desktop]") && said.contains(problem) && said.contains("fix:") && said.contains(fix), "{desktop}\n{said}");
    }
    // Check still passes cleanly with a full [desktop] block.
    let app = app_with_desktop("cfg-ok", "[desktop]\nmode = \"local\"\ntitlebar = \"inset\"\ntray = true\n");
    let (ok, said) = kumi(&["check", "--no-compile", "--dir", app.to_str().unwrap()]);
    assert!(ok && said.contains("kumi check: ok"), "{said}");
    for name in ["cfg-out", "cfg-bad", "cfg-ok"] {
        let _ = std::fs::remove_dir_all(std::env::temp_dir().join(format!("kumi-desktop-{}-{name}", std::process::id())));
    }
}

#[test]
fn macos_bundle_compiles_with_swiftc_when_on_macos() {
    if !cfg!(target_os = "macos") {
        say("skipped: not running on macOS (macOS .app swiftc build skipped)");
        return;
    }
    let out = folder("macos-build");
    generate("macos", &example(), &out);
    let build = Command::new("bash").arg(out.join("build.sh")).arg("--debug").current_dir(&out).output().expect("run build.sh");
    let combined = format!("{}{}", String::from_utf8_lossy(&build.stdout), String::from_utf8_lossy(&build.stderr));
    assert!(build.status.success(), "macOS desktop build.sh failed:\n{combined}");
    let warnings: Vec<&str> = combined.lines().filter(|l| l.contains(".swift:") && l.contains("warning:")).collect();
    assert!(warnings.is_empty(), "macOS desktop shell compiled with Swift warnings:\n{}", warnings.join("\n"));
    assert!(out.join("build/Invoicing.app/Contents/MacOS/Invoicing").exists(), "missing built binary");
    // Also verify Swift 6 strict concurrency mode with zero warnings.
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
        .current_dir(&out)
        .output()
        .expect("run swiftc -swift-version 6");
    let s6_combined = format!("{}{}", String::from_utf8_lossy(&swift6.stdout), String::from_utf8_lossy(&swift6.stderr));
    assert!(swift6.status.success(), "macOS desktop shell failed Swift 6 typecheck:\n{s6_combined}");
    let s6_warnings: Vec<&str> = s6_combined.lines().filter(|l| l.contains(".swift:") && l.contains("warning:")).collect();
    assert!(s6_warnings.is_empty(), "macOS desktop shell emitted Swift 6 warnings:\n{}", s6_warnings.join("\n"));
    say("macos: swiftc built Invoicing.app with 0 warnings (Swift 5 & Swift 6)");
    let _ = std::fs::remove_dir_all(out);
}

fn http_req(addr: &str, raw: &str) -> String {
    let mut stream = TcpStream::connect(addr).expect("connect to local desktop server");
    stream.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    stream.write_all(raw.as_bytes()).unwrap();
    let mut buf = Vec::new();
    let _ = stream.read_to_end(&mut buf);
    String::from_utf8_lossy(&buf).into_owned()
}

#[test]
fn embedded_server_enforces_desktop_token_announces_port_and_exits_on_stdin_eof() {
    let app_dir = folder("rt-app");
    std::fs::write(app_dir.join("kumi.toml"), "name = \"deskdemo\"\n").unwrap();
    std::fs::write(app_dir.join("schema.sql"), "CREATE TABLE notes (id INTEGER PRIMARY KEY, body TEXT NOT NULL);\n").unwrap();
    std::fs::create_dir_all(app_dir.join("scripts/home/index")).unwrap();
    std::fs::write(
        app_dir.join("scripts/home/index/spec.toml"),
        "kind = \"page\"\nroute = \"GET /\"\nactor = \"public\"\ntitle = \"Home\"\n\n[input]\n\n[output]\nmsg = \"text\"\n\n[effects]\n\n[[example]]\nname = \"ok\"\ninput = {}\nok = { msg = \"hi\" }\n",
    )
    .unwrap();
    std::fs::write(
        app_dir.join("scripts/home/index/body.rs"),
        "pub fn run(_cx: &mut Cx, _input: Input) -> Result<Output, Error> {\n    Ok(Output { msg: \"hi\".into() })\n}\n",
    )
    .unwrap();
    std::fs::write(app_dir.join("scripts/home/index/view.html"), "<p>{{ msg }}</p>\n").unwrap();
    // Add a SQLite fast-write action route to prove KUMI_DESKTOP_TOKEN cannot be bypassed via fast-writes.
    std::fs::create_dir_all(app_dir.join("scripts/notes/add")).unwrap();
    std::fs::write(
        app_dir.join("scripts/notes/add/spec.toml"),
        "kind = \"action\"\nroute = \"POST /notes\"\nactor = \"public\"\n\n[input]\nbody = { type = \"text\", max = 100 }\n\n[output]\nid = \"int\"\n\n[effects]\nwrite = [\"notes\"]\n\n[query.add]\nsql = \"INSERT INTO notes (body) VALUES (:body)\"\nargs = { body = \"text\" }\nreturns = \"id\"\n\n[[example]]\nname = \"adds note\"\ninput = { body = \"hello\" }\nok = { id = 1 }\n",
    )
    .unwrap();
    std::fs::write(
        app_dir.join("scripts/notes/add/body.rs"),
        "pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {\n    let id = cx.db.add(&input.body)?;\n    Ok(Output { id })\n}\n",
    )
    .unwrap();

    let (ok, build_out) = kumi(&["build", "--dir", app_dir.to_str().unwrap()]);
    assert!(ok, "kumi build failed:\n{build_out}");
    let bin = app_dir.join(".kumi/dev/deskdemo");
    assert!(bin.exists(), "missing built binary {}", bin.display());

    let token = "0123456789abcdef0123456789abcdef";
    let mut child = Command::new(&bin)
        .env("KUMI_ADDR", "127.0.0.1:0")
        .env("KUMI_DB", app_dir.join("desk.db"))
        .env("KUMI_DEV", "1")
        .env("KUMI_DESKTOP_TOKEN", token)
        .env("KUMI_DESKTOP_STDIN_WATCH", "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn built server");

    let stdin = child.stdin.take().unwrap();
    let stdout = child.stdout.take().unwrap();
    let mut reader = BufReader::new(stdout);
    let mut ready_addr = None;
    for _ in 0..32 {
        let mut line = String::new();
        if reader.read_line(&mut line).unwrap_or(0) == 0 {
            break;
        }
        if let Some(rest) = line.strip_prefix("KUMI_READY http://") {
            ready_addr = Some(rest.trim().to_string());
            break;
        }
    }
    let addr = ready_addr.expect("server did not print KUMI_READY http://<addr>");

    // 1. Unauthenticated request is refused with 403.
    let r1 = http_req(&addr, "GET / HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n");
    assert!(r1.starts_with("HTTP/1.1 403"), "expected 403 without token, got:\n{r1}");

    // 2. Wrong desktop-auth token is refused with 403.
    let r2 = http_req(&addr, "GET /_kumi/desktop-auth?token=wrongtoken123456 HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n");
    assert!(r2.starts_with("HTTP/1.1 403"), "expected 403 for wrong token, got:\n{r2}");

    // 3. Valid desktop-auth sets __kumi_desktop cookie and redirects safely.
    let r3 = http_req(&addr, &format!("GET /_kumi/desktop-auth?token={token}&next=/ HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n"));
    assert!(
        r3.starts_with("HTTP/1.1 303")
            && r3.contains("location: /\r\n")
            && r3.contains(&format!("set-cookie: __kumi_desktop={token}; Path=/; HttpOnly; SameSite=Strict")),
        "unexpected desktop-auth response:\n{r3}"
    );

    // 4. Open-redirect attempts in `next` (both `//` and `/\`) fall back to `/`.
    let r4 = http_req(&addr, &format!("GET /_kumi/desktop-auth?token={token}&next=//evil.com HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n"));
    assert!(r4.starts_with("HTTP/1.1 303") && r4.contains("location: /\r\n"), "open redirect not blocked:\n{r4}");
    let r4b = http_req(&addr, &format!("GET /_kumi/desktop-auth?token={token}&next=/%5Cevil.com HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n"));
    assert!(r4b.starts_with("HTTP/1.1 303") && r4b.contains("location: /\r\n"), "backslash open redirect not blocked:\n{r4b}");

    // 4c. Unauthenticated POST to a SQLite fast-write route MUST be refused with 403.
    let r4c = http_req(
        &addr,
        "POST /notes HTTP/1.1\r\nHost: localhost\r\nAccept: application/json\r\nContent-Type: application/json\r\nContent-Length: 16\r\nConnection: close\r\n\r\n{\"body\":\"pwned\"}",
    );
    assert!(r4c.starts_with("HTTP/1.1 403"), "expected 403 on unauthenticated fast-write POST, got:\n{r4c}");

    // 4d. Authenticated POST to the fast-write route succeeds.
    let r4d = http_req(
        &addr,
        &format!(
            "POST /notes HTTP/1.1\r\nHost: localhost\r\nAccept: application/json\r\nX-Kumi-Desktop-Token: {token}\r\nContent-Type: application/json\r\nContent-Length: 16\r\nConnection: close\r\n\r\n{{\"body\":\"valid\"}}"
        ),
    );
    assert!(r4d.starts_with("HTTP/1.1 200") && r4d.contains("\"id\":1"), "expected 200 id=1 on authorized POST, got:\n{r4d}");

    // 5. Request with __kumi_desktop cookie succeeds.
    let r5 = http_req(&addr, &format!("GET / HTTP/1.1\r\nHost: localhost\r\nAccept: text/html\r\nCookie: __kumi_desktop={token}\r\nConnection: close\r\n\r\n"));
    assert!(r5.starts_with("HTTP/1.1 200") && r5.contains("<p>hi</p>"), "expected 200 with cookie:\n{r5}");

    // 6. Request with X-Kumi-Desktop-Token header succeeds.
    let r6 = http_req(
        &addr,
        &format!("GET / HTTP/1.1\r\nHost: localhost\r\nAccept: application/json\r\nX-Kumi-Desktop-Token: {token}\r\nConnection: close\r\n\r\n"),
    );
    assert!(r6.starts_with("HTTP/1.1 200") && r6.contains("\"msg\":\"hi\""), "expected 200 with header:\n{r6}");

    // 7. Dropping stdin closes the pipe and shuts the server down cleanly without signals.
    drop(stdin);
    let start = Instant::now();
    let exited = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break Some(status);
        }
        if start.elapsed() > Duration::from_secs(5) {
            let _ = child.kill();
            break None;
        }
        std::thread::sleep(Duration::from_millis(25));
    };
    assert!(exited.is_some(), "server did not exit within 5s after stdin EOF");
    let _ = std::fs::remove_dir_all(app_dir);
}

#[test]
fn remote_api_only_app_supports_hyphen_id_permissions_hide_on_close_domains_universal_and_updater() {
    let app_dir = folder("api-remote-desktop");
    std::fs::write(
        app_dir.join("kumi.toml"),
        r##"format = 1
name = "chat_api"

[desktop]
name = "Chat Desktop"
id = "dk.example-co.chat"
version = "2.1.0"
mode = "remote"
url = "https://chat.example-co.dk"
start = "/?mode=desktop"
hide_on_close = true
domains = ["accounts.example-co.dk", "*.auth.example-co.dk"]
update_url = "https://releases.example-co.dk/latest.json"
shortcuts = [
    { key = "cmd+k", event = "kumi:palette", label = "Quick Switcher" },
    { key = "cmd+2", path = "/settings", label = "Settings" },
]

[desktop.permissions]
microphone = true
camera = "Chat Desktop uses the camera for team video huddles."
screen_capture = true
"##,
    )
    .unwrap();
    std::fs::write(app_dir.join("schema.sql"), "CREATE TABLE rooms (id INTEGER PRIMARY KEY, name TEXT NOT NULL);\n").unwrap();
    // API-only app: JSON action only, ZERO HTML page scripts.
    std::fs::create_dir_all(app_dir.join("scripts/rooms/ping")).unwrap();
    std::fs::write(
        app_dir.join("scripts/rooms/ping/spec.toml"),
        "kind = \"action\"\nroute = \"POST /api/ping\"\nactor = \"public\"\n[input]\n[output]\nok = \"bool\"\n[effects]\n[[example]]\nname = \"ok\"\ninput = {}\nok = { ok = true }\n",
    )
    .unwrap();
    std::fs::write(
        app_dir.join("scripts/rooms/ping/body.rs"),
        "pub fn run(_cx: &mut Cx, _input: Input) -> Result<Output, Error> { Ok(Output { ok: true }) }\n",
    )
    .unwrap();

    let mac = folder("api-remote-mac");
    let lin = folder("api-remote-lin");
    let win = folder("api-remote-win");

    let mac_out = generate("macos", &app_dir, &mac);
    assert!(mac_out.contains("Chat Desktop (dk.example-co.chat)") && mac_out.contains("mode remote") && mac_out.contains("0 pages"), "{mac_out}");
    generate("linux", &app_dir, &lin);
    generate("windows", &app_dir, &win);

    // Verify macOS generated files.
    let plist = std::fs::read_to_string(mac.join("Info.plist")).unwrap();
    for want in [
        "<string>dk.example-co.chat</string>",
        "<string>2.1.0</string>",
        "<key>NSMicrophoneUsageDescription</key>",
        "<key>NSCameraUsageDescription</key>",
        "<string>Chat Desktop uses the camera for team video huddles.</string>",
        "<key>NSScreenCaptureUsageDescription</key>",
    ] {
        assert!(plist.contains(want), "Info.plist missing `{want}`:\n{plist}");
    }
    let cfg = std::fs::read_to_string(mac.join("Generated/Config.swift")).unwrap();
    for want in [
        r#"static let id = "dk.example-co.chat""#,
        r#"static let version = "2.1.0""#,
        r#"static let startPath = "/?mode=desktop""#,
        "static let hideOnClose = true",
        "static let allowMicrophone = true",
        "static let allowCamera = true",
        "static let allowScreenCapture = true",
        r#"static let allowedDomains: [String] = ["accounts.example-co.dk", "*.auth.example-co.dk"]"#,
        r#"DesktopShortcut(label: "Settings", modifiers: ["cmd"], key: "2", path: "/settings", event: nil)"#,
    ] {
        assert!(cfg.contains(want), "Config.swift missing `{want}`:\n{cfg}");
    }
    let routes = std::fs::read_to_string(mac.join("Generated/Routes.swift")).unwrap();
    assert!(!routes.contains("let parts ="), "0-page Routes.swift should not emit unused `parts`:\n{routes}");
    let shell = std::fs::read_to_string(mac.join("Generated/Shell.swift")).unwrap();
    for want in [
        "userInitiatedAllowingIdleSystemSleep",
        "requestMediaCapturePermissionFor",
        "mediaTypesRequiringUserActionForPlayback = []",
        "AppConfig.tray || AppConfig.hideOnClose",
        "checkForUpdates",
        "kumi:update",
    ] {
        assert!(shell.contains(want), "Shell.swift missing `{want}`");
    }
    let app_swift = std::fs::read_to_string(mac.join("App.swift")).unwrap();
    assert!(app_swift.contains("!(AppConfig.tray || AppConfig.hideOnClose)"), "{app_swift}");
    let menus = std::fs::read_to_string(mac.join("Menus.swift")).unwrap();
    assert!(menus.contains("Check for Updates"), "{menus}");
    let bridge = std::fs::read_to_string(mac.join("Generated/Bridge.swift")).unwrap();
    assert!(bridge.contains("checkForUpdate"), "{bridge}");
    let build_sh = std::fs::read_to_string(mac.join("build.sh")).unwrap();
    for want in ["--arch", "universal", "lipo -create", "--sign"] {
        assert!(build_sh.contains(want), "build.sh missing `{want}`");
    }

    // Verify Linux & Windows generated files.
    for dir in [&lin, &win] {
        let cargo = std::fs::read_to_string(dir.join("Cargo.toml")).unwrap();
        assert!(cargo.contains(r#"version = "2.1.0""#), "{cargo}");
        let rcfg = std::fs::read_to_string(dir.join("src/generated/config.rs")).unwrap();
        for want in [
            r#"pub const ID: &str = "dk.example-co.chat";"#,
            r#"pub const VERSION: &str = "2.1.0";"#,
            r#"pub const START_PATH: &str = "/?mode=desktop";"#,
            "pub const HIDE_ON_CLOSE: bool = true;",
            "pub const ALLOW_MICROPHONE: bool = true;",
            "pub const ALLOW_CAMERA: bool = true;",
            "pub const ALLOW_SCREEN_CAPTURE: bool = true;",
            r#"pub const ALLOWED_DOMAINS: &[&str] = &["accounts.example-co.dk", "*.auth.example-co.dk"];"#,
        ] {
            assert!(rcfg.contains(want), "config.rs missing `{want}`:\n{rcfg}");
        }
        let rshell = std::fs::read_to_string(dir.join("src/generated/shell.rs")).unwrap();
        assert!(rshell.contains("url_allowed") && rshell.contains("checkForUpdate") && rshell.contains("HIDE_ON_CLOSE"), "shell.rs missing new features");
    }

    // Default omitted `start` on a 0-page remote app falls back to "/".
    let no_start = app_dir.join("kumi.toml");
    let stripped = std::fs::read_to_string(&no_start).unwrap().replace("start = \"/?mode=desktop\"\n", "");
    std::fs::write(&no_start, stripped).unwrap();
    generate("macos", &app_dir, &mac);
    assert!(std::fs::read_to_string(mac.join("Generated/Config.swift")).unwrap().contains(r#"static let startPath = "/""#));

    for d in [app_dir, mac, lin, win] {
        let _ = std::fs::remove_dir_all(d);
    }
}

#[test]
fn linux_gtk_webview_secret_permissions_and_local_root_start() {
    let base = folder("linux-gtk-sec");
    let app_dir = base.join("app");
    let lin = base.join("lin");
    let mac = base.join("mac");
    std::fs::create_dir_all(app_dir.join("scripts/site/home")).unwrap();
    std::fs::write(
        app_dir.join("kumi.toml"),
        r#"name = "desk_sec"
format = 1
kumi = ">=0.1.0"
database = "sqlite"

[desktop]
name = "DeskSec"
id = "dev.example.desksec"
mode = "local"
start = "/"
"#,
    )
    .unwrap();
    std::fs::write(app_dir.join("schema.sql"), "-- empty\n").unwrap();
    std::fs::write(
        app_dir.join("scripts/site/home/spec.toml"),
        r#"kind = "page"
route = "GET /"
actor = "public"
title = "Home"

[output]
msg = "text"

[[example]]
name = "renders"
ok = { msg = "hi" }
html_contains = ["hi"]
"#,
    )
    .unwrap();
    std::fs::write(
        app_dir.join("scripts/site/home/body.rs"),
        "pub fn run(_cx: &mut Cx, _input: Input) -> Result<Output, Error> {\n    Ok(Output { msg: \"hi\".to_string() })\n}\n",
    )
    .unwrap();
    std::fs::write(app_dir.join("scripts/site/home/view.html"), "<p>{{ msg }}</p>\n").unwrap();

    // 1. `[desktop] start = "/"` works in `mode = "local"` when a bare `GET /` page exists.
    generate("linux", &app_dir, &lin);
    generate("macos", &app_dir, &mac);
    let rcfg = std::fs::read_to_string(lin.join("src/generated/config.rs")).unwrap();
    assert!(rcfg.contains(r#"pub const START_PATH: &str = "/";"#), "{rcfg}");

    // 2. Linux generated shell uses `build_gtk(default_vbox)` so GTK windows actually render WebKitGTK,
    //    and protects data dir (0700), `.secrets` (0600 from first byte + tighten existing), and `app.db*` (0600).
    let rshell = std::fs::read_to_string(lin.join("src/generated/shell.rs")).unwrap();
    for want in [
        "#[cfg(target_os = \"linux\")]",
        "use tao::platform::unix::WindowExtUnix as _;",
        "use wry::WebViewBuilderExtUnix as _;",
        "window.default_vbox()",
        "webview_builder.build_gtk(vbox)",
        "tighten_mode(&dir, 0o700)",
        "tighten_mode(&files_dir, 0o700)",
        "tighten_mode(&path, 0o600)",
        ".mode(0o600)",
        "std::fs::rename(&tmp, &path)",
        "\"app.db\", \"app.db-wal\", \"app.db-shm\"",
    ] {
        assert!(rshell.contains(want), "Linux shell.rs missing `{want}`");
    }

    // 3. macOS generated shell also sets 0700 on data dir & 0600 from first byte on `.secrets` + tightens existing.
    let mshell = std::fs::read_to_string(mac.join("Generated/Shell.swift")).unwrap();
    for want in [
        "attributes: [.posixPermissions: 0o700]",
        "attributes: [.posixPermissions: 0o600]",
        "replaceItemAt(file, withItemAt: tmp)",
        "\"app.db\", \"app.db-wal\", \"app.db-shm\"",
    ] {
        assert!(mshell.contains(want), "macOS Shell.swift missing `{want}`");
    }

    // 4. Unknown local route path `start = "/missing"` is rejected with a helpful error.
    let bad = std::fs::read_to_string(app_dir.join("kumi.toml")).unwrap().replace("start = \"/\"", "start = \"/missing\"");
    std::fs::write(app_dir.join("kumi.toml"), bad).unwrap();
    let (ok, out) = kumi(&["desktop", "linux", "--dir", app_dir.to_str().unwrap(), "--out", base.join("bad").to_str().unwrap()]);
    assert!(!ok, "expected unknown local start path to fail:\n{out}");
    assert!(out.contains("does not match any page"), "unexpected output:\n{out}");
}
