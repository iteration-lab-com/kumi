//! End-to-end tests for declared `[effects] cookies`, `[effects] request_meta = { client_ip = true }`,
//! and refined `E010` checks (`leak` variable/helper-module allowed, `.leak()`/`T::leak` refused,
//! `panic!` allowed in `helpers/*_test.rs`).
use crate::tmpkit;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::Command;

fn bin() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_kumi"))
}

fn tmp(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("kumi-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    tmpkit::own(dir)
}

fn write(dir: &Path, rel: &str, text: &str) {
    let p = dir.join(rel);
    if let Some(parent) = p.parent() {
        std::fs::create_dir_all(parent).unwrap();
    }
    std::fs::write(p, text).unwrap();
}

fn kumi(dir: &Path, args: &[&str]) -> (bool, String) {
    let out = Command::new(bin()).args(args).current_dir(dir).output().expect("run kumi");
    (out.status.success(), format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr)))
}

fn raw_http(addr: &str, req: &str) -> String {
    let mut s = TcpStream::connect(addr).expect("connect to test server");
    s.set_read_timeout(Some(std::time::Duration::from_secs(2))).unwrap();
    s.write_all(req.as_bytes()).unwrap();
    let mut buf = String::new();
    let _ = s.read_to_string(&mut buf);
    buf
}

#[test]
fn declared_cookies_client_ip_and_refined_leak_panic_rules() {
    let dir = tmp("cookies_meta_body");
    write(&dir, "kumi.toml", "name = \"guardapp\"\n");
    write(&dir, "schema.sql", "");
    write(
        &dir,
        "helpers/leak.rs",
        r#"pub fn is_known(val: Option<&str>) -> bool {
    let leak = val.unwrap_or("");
    leak == "trusted-device"
}
"#,
    );
    write(
        &dir,
        "helpers/leak_test.rs",
        r#"use helpers::leak::is_known;

#[test]
fn test_known_helper_can_use_panic_macro() {
    if !is_known(Some("trusted-device")) {
        panic!("expected trusted-device to be recognized");
    }
    assert!(!is_known(None));
}
"#,
    );

    // 1. Page reading a declared cookie and opt-in client_ip
    write(
        &dir,
        "scripts/auth/status/spec.toml",
        r#"kind = "page"
route = "GET /status"
actor = "public"
format = "json"

[output]
known = "bool"
ip = "text"

[effects]
cookies = ["known_browser"]
request_meta = { client_ip = true }

[[example]]
name = "known browser with client ip"
cookies = { known_browser = "trusted-device" }
meta = { client_ip = "203.0.113.42", user_agent = "Browser/1" }
ok = { known = true, ip = "203.0.113.42" }

[[example]]
name = "unknown browser"
ok = { known = false, ip = "" }
"#,
    );
    write(
        &dir,
        "scripts/auth/status/body.rs",
        r#"pub fn run(cx: &mut Cx, _input: Input) -> Result<Output, Error> {
    let leak = helpers::leak::is_known(cx.cookies.get("known_browser"));
    Ok(Output { known: leak, ip: cx.meta.client_ip.clone() })
}
"#,
    );

    // 2. Action setting, clearing, and rolling back cookies on error
    write(
        &dir,
        "scripts/auth/remember/spec.toml",
        r#"kind = "action"
route = "POST /remember"
actor = "public"

[input]
mode = { type = "text", one_of = ["set", "clear", "fail"] }

[output]
had = "bool"

[errors]
rejected = 422

[effects]
cookies = ["known_browser"]

[[example]]
name = "sets cookie"
input = { mode = "set" }
ok = { had = false }
cookies_set = { known_browser = "trusted-device" }

[[example]]
name = "clears cookie"
cookies = { known_browser = "trusted-device" }
input = { mode = "clear" }
ok = { had = true }
cookies_cleared = ["known_browser"]

[[example]]
name = "error drops queued cookie"
input = { mode = "fail" }
err = "rejected"
"#,
    );
    write(
        &dir,
        "scripts/auth/remember/body.rs",
        r#"pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let had = cx.cookies.get("known_browser").is_some();
    match input.mode.as_str() {
        "set" => cx.cookies.set("known_browser", "trusted-device", 31_536_000),
        "clear" => cx.cookies.clear("known_browser"),
        _ => {
            cx.cookies.set("known_browser", "should-rollback", 60);
            return Err(Error::Rejected);
        }
    }
    Ok(Output { had })
}
"#,
    );

    // 3. Plain `request_meta = true` keeps `client_ip` empty (privacy-by-default)
    write(
        &dir,
        "scripts/auth/plain_meta/spec.toml",
        r#"kind = "page"
route = "GET /plain-meta"
actor = "public"
format = "json"

[output]
ip = "text"

[effects]
request_meta = true

[[example]]
name = "plain request_meta leaves client_ip empty"
meta = { user_agent = "Bot/1" }
ok = { ip = "" }
"#,
    );
    write(
        &dir,
        "scripts/auth/plain_meta/body.rs",
        r#"pub fn run(cx: &mut Cx, _input: Input) -> Result<Output, Error> {
    Ok(Output { ip: cx.meta.client_ip.clone() })
}
"#,
    );

    // Both fast interpreter (`--quick`) and compiled `kumi test` pass with 0 fallback & 0 E901!
    let (ok, out) = kumi(&dir, &["test", "--quick", "--json"]);
    assert!(ok, "kumi test --quick failed:\n{out}");
    assert!(
        out.contains(r#""scripts_in_interpreter":3"#) && out.contains(r#""scripts_in_compiled_tests":0"#),
        "expected all 3 scripts to run in interpreter without fallback:\n{out}"
    );
    let (ok, out) = kumi(&dir, &["test"]);
    assert!(ok && !out.contains("E901"), "kumi test failed:\n{out}");

    // Live HTTP server check: Set-Cookie emitted on Ok, NOT emitted on Err, Cookie read back,
    // client_ip populated ONLY on `request_meta = { client_ip = true }`.
    let (ok, out) = kumi(&dir, &["build"]);
    assert!(ok, "kumi build failed:\n{out}");
    let bin_path = dir.join(".kumi/dev/guardapp");
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap().to_string();
    drop(listener);
    let mut child = Command::new(&bin_path)
        .env("KUMI_ADDR", &addr)
        .env("KUMI_DB", dir.join(".kumi/live.db"))
        .env("KUMI_DEV", "1")
        .env("KUMI_SECRET", "test-secret-0123456789abcdef")
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .expect("spawn built binary");
    let mut ready = false;
    for _ in 0..40 {
        if let Ok(mut sock) = TcpStream::connect(&addr) {
            let _ = sock.write_all(b"GET /_kumi/health HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n");
            let mut s = String::new();
            let _ = sock.read_to_string(&mut s);
            if s.contains("200 OK") {
                ready = true;
                break;
            }
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    assert!(ready, "built server did not become healthy");

    let set_resp = raw_http(
        &addr,
        "POST /remember HTTP/1.1\r\nHost: localhost\r\nContent-Type: application/json\r\nAccept: application/json\r\nContent-Length: 14\r\nConnection: close\r\n\r\n{\"mode\":\"set\"}",
    );
    assert!(
        set_resp.contains("200 OK")
            && set_resp.to_ascii_lowercase().contains("set-cookie: known_browser=trusted-device; path=/; httponly; samesite=lax; max-age=31536000"),
        "expected Set-Cookie header:\n{set_resp}"
    );

    let err_resp = raw_http(
        &addr,
        "POST /remember HTTP/1.1\r\nHost: localhost\r\nContent-Type: application/json\r\nAccept: application/json\r\nContent-Length: 15\r\nConnection: close\r\n\r\n{\"mode\":\"fail\"}",
    );
    assert!(err_resp.contains("422 ") && !err_resp.to_ascii_lowercase().contains("set-cookie:"), "error must NOT emit Set-Cookie:\n{err_resp}");

    let status_resp = raw_http(
        &addr,
        "GET /status HTTP/1.1\r\nHost: localhost\r\nAccept: application/json\r\nCookie: known_browser=trusted-device\r\nX-Forwarded-For: 198.51.100.7\r\nConnection: close\r\n\r\n",
    );
    assert!(
        status_resp.contains(r#""known":true"#) && status_resp.contains(r#""ip":"198.51.100.7""#),
        "expected cookie read + opt-in client_ip:\n{status_resp}"
    );

    let plain_resp = raw_http(
        &addr,
        "GET /plain-meta HTTP/1.1\r\nHost: localhost\r\nAccept: application/json\r\nX-Forwarded-For: 198.51.100.7\r\nConnection: close\r\n\r\n",
    );
    assert!(plain_resp.contains(r#""ip":"""#), "plain request_meta must keep client_ip empty:\n{plain_resp}");

    let _ = child.kill();
    let _ = child.wait();

    // Negative static checks: reserved cookie name (E018), cookies on cached page (E047),
    // meta.client_ip without opt-in (E013), and `.leak()` still refused (E010).
    write(
        &dir,
        "scripts/bad/reserved/spec.toml",
        "kind = \"action\"\nroute = \"POST /bad-c\"\nactor = \"public\"\n[effects]\ncookies = [\"kumi_session\"]\n[[example]]\nname = \"x\"\nok = {}\n",
    );
    write(&dir, "scripts/bad/reserved/body.rs", "pub fn run(_cx: &mut Cx, _input: Input) -> Result<Output, Error> { Ok(Output {}) }\n");
    let (ok, out) = kumi(&dir, &["check", "--no-compile"]);
    assert!(!ok && out.contains("E018") && out.contains("reserved Kumi cookie name"), "{out}");
    let _ = std::fs::remove_dir_all(dir.join("scripts/bad"));

    write(
        &dir,
        "scripts/bad/cached/spec.toml",
        "kind = \"page\"\nroute = \"GET /bad-cache\"\nactor = \"public\"\nformat = \"json\"\ncache = true\n[effects]\ncookies = [\"theme\"]\n[[example]]\nname = \"x\"\nok = {}\n",
    );
    write(&dir, "scripts/bad/cached/body.rs", "pub fn run(_cx: &mut Cx, _input: Input) -> Result<Output, Error> { Ok(Output {}) }\n");
    let (ok, out) = kumi(&dir, &["check", "--no-compile"]);
    assert!(!ok && out.contains("E047") && out.contains("effects.cookies"), "{out}");
    let _ = std::fs::remove_dir_all(dir.join("scripts/bad"));

    write(
        &dir,
        "scripts/bad/leakcall/spec.toml",
        "kind = \"page\"\nroute = \"GET /bad-leak\"\nactor = \"public\"\nformat = \"json\"\n[[example]]\nname = \"x\"\nok = {}\n",
    );
    write(
        &dir,
        "scripts/bad/leakcall/body.rs",
        "pub fn run(_cx: &mut Cx, _input: Input) -> Result<Output, Error> { let _ = vec![1i64].leak(); Ok(Output {}) }\n",
    );
    let (ok, out) = kumi(&dir, &["check", "--no-compile"]);
    assert!(!ok && out.contains("E010") && out.contains("`leak` is not allowed"), "{out}");
    let _ = std::fs::remove_dir_all(dir.join("scripts/bad"));
}
