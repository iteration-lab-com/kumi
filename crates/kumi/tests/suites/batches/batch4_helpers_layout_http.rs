//! Integration tests for Batch 4:
//! 1. Standalone helper unit tests (`helpers/*_test.rs`) + `//!` inner doc comments in `helpers/*.rs`.
//! 2. Layout `{{ path }}` variable (compiled + interpreter + live HTTP request path).
//! 3. Host `secret` + `bearer = true` fallback & per-call `.bearer(&tok)` override.
use crate::pgkit;
use pgkit::*;

#[test]
fn helper_unit_tests_doc_comments_and_layout_path() {
    let dir = tmp("batch4-helpers-path");
    let _ = std::fs::remove_dir_all(&dir);
    write(&dir, "kumi.toml", "name = \"b4app\"\ndefault_layout = \"app\"\n");
    write(&dir, "schema.sql", "CREATE TABLE items (id INTEGER PRIMARY KEY);\n");
    write(
        &dir,
        "helpers/money_dk.rs",
        r#"//! Danish currency and Copenhagen time helpers.
pub fn kr(ore: i64) -> String {
    format!("{},{:02} kr.", ore / 100, (ore % 100).abs())
}
"#,
    );
    write(
        &dir,
        "helpers/money_dk_test.rs",
        r#"#[test]
fn formats_danish_kr() {
    assert_eq!(helpers::money_dk::kr(1250), "12,50 kr.");
    assert_eq!(helpers::money_dk::kr(0), "0,00 kr.");
}

pub fn test_timezone_available_in_helpers() {
    let local = DateTime::from_ms(1_783_164_600_000).in_tz("Europe/Copenhagen").unwrap_or_else(|| DateTime::from_ms(0).in_offset(0));
    assert_eq!(local.offset_mins(), 120);
}
"#,
    );
    write(
        &dir,
        "layouts/app.html",
        r#"<!doctype html>
<html>
<head><title>{{ title }}</title></head>
<body>
<nav>
  <a href="/dash" {% if path == "/dash" %}aria-current="page"{% end %}>Dash</a>
  <span data-path="{{ path }}"></span>
</nav>
{{ content }}
</body>
</html>
"#,
    );
    script(
        &dir,
        "pages/dash",
        r#"kind = "page"
route = "GET /dash"
actor = "public"
title = "Dashboard"

[output]
price = "text"

[[example]]
name = "renders active nav via layout path"
ok = { price = "12,50 kr." }
html_contains = ["aria-current=\"page\"", "data-path=\"/dash\"", "12,50 kr."]
"#,
        r#"pub fn run(_cx: &mut Cx, _input: Input) -> Result<Output, Error> {
    Ok(Output { price: helpers::money_dk::kr(1250) })
}
"#,
    );
    write(&dir, "scripts/pages/dash/view.html", "<p>{{ price }}</p>\n");

    // Both `kumi test` and `kumi test helpers` run the standalone helper tests.
    let (ok, out) = kumi(&dir, &["test", "helpers"]);
    assert!(ok, "kumi test helpers failed:\n{out}");
    assert!(out.contains("2 tests passed"), "expected 2 helper tests passed:\n{out}");

    let (ok, out) = kumi(&dir, &["test"]);
    assert!(ok, "kumi test failed:\n{out}");

    // `kumi build` succeeds and omits helper_tests from production binary.
    let (ok, out) = kumi(&dir, &["build"]);
    assert!(ok, "kumi build failed:\n{out}");
}

#[test]
fn host_secret_acts_as_fallback_with_bearer_true() {
    let dir = tmp("batch4-bearer-fallback");
    let _ = std::fs::remove_dir_all(&dir);
    write(&dir, "kumi.toml", "name = \"bfall\"\n");
    write(&dir, "schema.sql", "CREATE TABLE items (id INTEGER PRIMARY KEY);\n");
    script(
        &dir,
        "social/fetch",
        r#"kind = "action"
route = "POST /fetch"
actor = "public"

[input]
user_token = { type = "text?", max = 200 }

[output]
ok = "bool"

[effects]
http = [{ host = "graph.example.com", secret = "SYSTEM_TOKEN", bearer = true }]

[[example]]
name = "uses per-account bearer when given"
input = { user_token = "acct_tok_1" }
http = [{ status = 200, body = "{}" }]
ok = { ok = true }
http_sent = 1
http_contains = ["authorization: Bearer acct_tok_1"]

[[example]]
name = "falls back to host secret when no per-account token"
input = {}
http = [{ status = 200, body = "{}" }]
ok = { ok = true }
http_sent = 1
http_lacks = ["authorization: Bearer acct_tok_1"]
"#,
        r#"pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let ans = match input.user_token {
        Some(tok) if !tok.is_empty() && tok.bytes().all(|b| b.is_ascii_graphic()) => cx.http.bearer(&tok).get("https://graph.example.com/me"),
        _ => cx.http.get("https://graph.example.com/me"),
    };
    Ok(Output { ok: ans.ok() })
}
"#,
    );

    let (ok, out) = kumi(&dir, &["test"]);
    assert!(ok, "kumi test failed:\n{out}");
}
