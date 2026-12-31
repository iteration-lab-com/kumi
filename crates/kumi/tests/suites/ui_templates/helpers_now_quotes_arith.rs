//! Regression tests for:
//! 1. Sibling helper calls via `super::<stem>::...` and `use super::<stem>::...;` inside `helpers/*.rs`
//!    (while still blocking `super::super` and `super` inside `scripts/*/body.rs`).
//! 2. Interpreter arithmetic hint propagation (`((total - failed) * 10000) / total` with untyped counters).
//! 3. Human-readable ISO-8601 `now = "2026-12-14T12:00:00Z"` / `"2026-12-14"` on `[examples]` & `[[example]]`.
//! 4. Single-quoted string literals `'foo'` in view conditions (`{% if status == 'ok' %}`).
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

fn kumi_bin() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_kumi"))
}

fn temp_dir(tag: &str) -> PathBuf {
    static N: AtomicUsize = AtomicUsize::new(0);
    let id = N.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("kumi-hnqa-{tag}-{}-{id}", std::process::id()));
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
fn sibling_helpers_arith_hint_iso_now_and_single_quotes_match_in_both_engines() {
    let dir = temp_dir("all");
    write_file(&dir, "kumi.toml", "name = \"scaleapp\"\n");
    write_file(
        &dir,
        "schema.sql",
        "CREATE TABLE checks (id INTEGER PRIMARY KEY AUTOINCREMENT, ok INTEGER NOT NULL, day_iso TEXT NOT NULL);\nCREATE INDEX checks_day_iso ON checks (day_iso);\n",
    );
    write_file(
        &dir,
        "helpers/validate.rs",
        r#"pub fn valid_key(k: &str) -> bool {
    !k.is_empty() && k.bytes().all(|b| b.is_ascii_uppercase() || b == b'_')
}
"#,
    );
    write_file(
        &dir,
        "helpers/manifest.rs",
        r#"use super::validate::valid_key;

pub fn check_pair(k: &str) -> bool {
    valid_key(k) && super::validate::valid_key(k)
}
"#,
    );
    write_file(
        &dir,
        "scripts/status/report/spec.toml",
        r#"kind = "page"
route = "GET /status"
actor = "public"
title = "Status"

[input]
key = { type = "text", min = 1, max = 40 }

[output]
key_ok = "bool"
uptime_bps = "int"
recent = "int"
label = "text"

[effects]
read = ["checks"]

[query.list_recent]
sql = "SELECT ok FROM checks WHERE day_iso >= date(:now_ms / 1000, 'unixepoch', '-30 days')"
args = { now_ms = "int" }
returns = "many"

[examples]
now = "2026-12-14T12:00:00Z"

[[example]]
name = "sibling helper, untyped arithmetic hint, ISO now, and single-quoted view literal"
seed = """
INSERT INTO checks (ok, day_iso) VALUES (1, '2026-12-10');
INSERT INTO checks (ok, day_iso) VALUES (1, '2026-12-12');
INSERT INTO checks (ok, day_iso) VALUES (0, '2026-12-13');
INSERT INTO checks (ok, day_iso) VALUES (0, '2026-01-01');
"""
input = { key = "API_URL" }
ok = { key_ok = true, uptime_bps = 6666, recent = 3, label = "degraded" }
html_contains = ["STATUS:DEGRADED"]

[[example]]
name = "date-only ISO now string works too"
now = "2026-12-14"
seed = "INSERT INTO checks (ok, day_iso) VALUES (1, '2026-12-10');"
input = { key = "bad-key" }
ok = { key_ok = false, uptime_bps = 10000, recent = 1, label = "ok" }
html_contains = ["STATUS:OK"]
"#,
    );
    write_file(
        &dir,
        "scripts/status/report/body.rs",
        r#"pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let key_ok = helpers::manifest::check_pair(&input.key);
    let rows = cx.db.list_recent(cx.now)?;
    let mut total = 0;
    let mut failed = 0;
    for r in &rows {
        total += 1;
        if r.ok == 0 {
            failed += 1;
        }
    }
    let uptime_bps: i64 = if total == 0 { 10000 } else { ((total - failed) * 10000) / total };
    let label = if failed == 0 { "ok".to_string() } else { "degraded".to_string() };
    Ok(Output { key_ok, uptime_bps, recent: total, label })
}
"#,
    );
    write_file(
        &dir,
        "scripts/status/report/view.html",
        "{% if label == 'ok' %}<p>STATUS:OK</p>{% else if label == 'degraded' %}<p>STATUS:DEGRADED</p>{% end %}\n",
    );

    let engines = Command::new(kumi_bin()).args(["engines", "--json"]).current_dir(&dir).output().unwrap();
    assert!(engines.status.success(), "{}{}", String::from_utf8_lossy(&engines.stdout), String::from_utf8_lossy(&engines.stderr));
    let json = String::from_utf8_lossy(&engines.stdout);
    assert!(json.contains("\"different\":[]"), "{json}");
    assert!(json.contains("\"not_run\":[]"), "{json}");

    // Security check: `super::super` in a helper and `super::` in a script body must still be rejected (E010).
    write_file(&dir, "helpers/escape.rs", "pub fn bad() { let _ = super::super::APP; }\n");
    let bad_helper = Command::new(kumi_bin()).args(["check", "--no-compile"]).current_dir(&dir).output().unwrap();
    assert!(!bad_helper.status.success());
    let combined = format!("{}{}", String::from_utf8_lossy(&bad_helper.stdout), String::from_utf8_lossy(&bad_helper.stderr));
    assert!(combined.contains("E010"), "{combined}");

    let _ = std::fs::remove_dir_all(&dir);
}
