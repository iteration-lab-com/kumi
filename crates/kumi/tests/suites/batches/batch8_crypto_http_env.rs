//! End-to-end tests for Batch 8 ergonomics:
//! - `kumi seal` CLI (deterministic dev key + `--key-env`) & `kumi docs crypto`
//! - `cx.crypto.try_open` error reasons, passing `&Crypto` to `helpers/*.rs`, `db = [{ sql, opens }]`
//! - Static `E042` refusal of `cx.http.bearer(..).post_json_later(..)`
//! - `[http] user_agent` app default, `basic = true` HTTP Basic auth, `[[example]] http` headers + redirect chain, `HttpAnswer.final_url`
//! - `[effects] env` + `cx.env.get("NAME")` + `[[example]] env = { ... }` + `E003` secret/KUMI_ guard
//! - Unlayered `[hidden]{display:none!important}` outside `@layer base{...}`
use crate::tmpkit;

use std::fs;
use std::path::Path;
use std::process::Command;

fn kumi() -> &'static str {
    env!("CARGO_BIN_EXE_kumi")
}

fn write(root: &Path, rel: &str, body: &str) {
    let p = root.join(rel);
    if let Some(parent) = p.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(p, body).unwrap();
}

#[test]
fn batch8_seal_crypto_helpers_http_env_and_hidden_css() {
    // 1. `kumi seal` deterministic output & `--key-env`, plus `kumi docs crypto`.
    let s1 = Command::new(kumi()).args(["seal", "tok_live_42"]).output().unwrap();
    assert!(s1.status.success(), "seal failed: {}", String::from_utf8_lossy(&s1.stderr));
    let tok1 = String::from_utf8_lossy(&s1.stdout).trim().to_string();
    assert!(tok1.starts_with("enc:v1:"), "expected enc:v1: token, got {tok1:?}");

    let s2 = Command::new(kumi()).args(["seal", "tok_live_42"]).output().unwrap();
    assert!(s2.status.success());
    assert_eq!(tok1, String::from_utf8_lossy(&s2.stdout).trim(), "dev seal should be deterministic");

    let s3 = Command::new(kumi())
        .args(["seal", "tok_live_42", "--key-env", "MY_CUSTOM_ENC_KEY"])
        .env("MY_CUSTOM_ENC_KEY", "custom-key-for-testing-at-least-16-bytes")
        .output()
        .unwrap();
    assert!(s3.status.success(), "seal --key-env failed: {}", String::from_utf8_lossy(&s3.stderr));
    let tok_custom = String::from_utf8_lossy(&s3.stdout).trim().to_string();
    assert!(tok_custom.starts_with("enc:v1:") && tok_custom != tok1);

    let docs = Command::new(kumi()).args(["docs", "crypto"]).output().unwrap();
    assert!(docs.status.success(), "docs crypto failed: {}", String::from_utf8_lossy(&docs.stderr));
    let docs_out = String::from_utf8_lossy(&docs.stdout);
    assert!(docs_out.contains("kumi seal") && docs_out.contains("KUMI_ENCRYPTION_KEY_OLD"), "{docs_out}");

    // 2. Full app exercising crypto + helpers + db opens + HTTP redirects/final_url/headers/basic/UA + env + CSS.
    let dir = tmpkit::own(std::env::temp_dir().join(format!("kumi-batch8-{}", std::process::id())));
    write(
        &dir,
        "kumi.toml",
        r#"name = "batch8"
format = 1
schema = "schema.sql"
default_layout = "main"

[ui]
tailwind = true

[http]
user_agent = "CatalogBot/2.0"
"#,
    );
    write(
        &dir,
        "schema.sql",
        r#"CREATE TABLE accounts (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  label TEXT NOT NULL,
  token_enc TEXT NOT NULL
);
"#,
    );
    write(&dir, "layouts/main.html", "<!doctype html><html><head><title>{{ title }}</title></head><body>{{ content }}</body></html>");
    // Shared helper taking `&Crypto` directly (no closure workaround needed).
    write(
        &dir,
        "helpers/vault.rs",
        r#"pub fn describe_open(crypto: &Crypto, raw: &str) -> String {
    match crypto.try_open(raw) {
        Ok(plain) => format!("ok:{plain}"),
        Err(why) => format!("err:{why}"),
    }
}
"#,
    );
    write(
        &dir,
        "helpers/vault_test.rs",
        r#"#[test]
fn try_open_reports_reasons() {
    let c = Crypto::for_call(7, true);
    let sealed = c.seal("alpha");
    assert_eq!(helpers::vault::describe_open(&c, &sealed), "ok:alpha");
    assert_eq!(helpers::vault::describe_open(&c, ""), "err:empty");
    assert_eq!(helpers::vault::describe_open(&c, "plain"), "err:unsealed");
    assert_eq!(helpers::vault::describe_open(&c, "enc:v1:!!!"), "err:malformed");
}
"#,
    );

    // Script 1: crypto + helper + db opens + opening CLI-sealed seed value.
    write(
        &dir,
        "scripts/vault/save/spec.toml",
        &format!(
            r#"kind = "action"
route = "POST /vault/save"
actor = "public"

[input]
label = {{ type = "text", min = 1, max = 60 }}
token = {{ type = "text", min = 1, max = 200 }}
existing = {{ type = "text", max = 400, optional = true }}

[output]
id = "int"
existing_status = "text"

[effects]
read = ["accounts"]
write = ["accounts"]
crypto = true

[query.insert]
sql = "INSERT INTO accounts (label, token_enc) VALUES (:label, :token_enc)"
args = {{ label = "text", token_enc = "text" }}
returns = "id"

[[example]]
name = "seals token and opens cli-sealed value via helper"
input = {{ label = "primary", token = "tok_live_42", existing = "{tok1}" }}
ok = {{ existing_status = "ok:tok_live_42" }}
db = [{{ sql = "SELECT token_enc FROM accounts WHERE label = 'primary'", opens = "tok_live_42" }}]

[[example]]
name = "distinguishes empty vs unsealed in try_open"
input = {{ label = "empty", token = "tok_2", existing = "" }}
ok = {{ existing_status = "err:empty" }}
db = [{{ sql = "SELECT token_enc FROM accounts WHERE label = 'empty'", opens = "tok_2" }}]
"#
        ),
    );
    write(
        &dir,
        "scripts/vault/save/body.rs",
        r#"pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let sealed = cx.crypto.seal(&input.token);
    let id = cx.db.insert(&input.label, &sealed)?;
    let existing_status = helpers::vault::describe_open(&cx.crypto, input.existing.as_deref().unwrap_or(""));
    Ok(Output { id, existing_status })
}
"#,
    );

    // Script 2: HTTP redirects with staged headers + final_url + app default User-Agent + HTTP Basic host.
    write(
        &dir,
        "scripts/sync/fetch/spec.toml",
        r#"kind = "action"
route = "POST /sync/fetch"
actor = "public"

[input]
url = { type = "text", min = 1, max = 300 }

[output]
final_url = "text"
etag = "text"
basic_status = "int"

[effects]
http = [
  { host = "cdn.example.com", follow_redirects = true },
  { host = "oauth.example.com", secret = "OAUTH_BASIC_CREDS", basic = true, optional = true }
]

[[example]]
name = "follows redirect chain in test and sends app user-agent"
input = { url = "https://cdn.example.com/start" }
http = [
  { status = 301, headers = { location = "/final/page" } },
  { status = 200, body = "hello", headers = { etag = "v2" } },
  { status = 200, body = "{\"access_token\":\"ok\"}" }
]
ok = { final_url = "https://cdn.example.com/final/page", etag = "v2", basic_status = 200 }
http_sent = 2
http_contains = ["user-agent: CatalogBot/2.0", "authorization: Basic <OAUTH_BASIC_CREDS>"]
"#,
    );
    write(
        &dir,
        "scripts/sync/fetch/body.rs",
        r#"pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    if !input.url.starts_with("https://cdn.example.com/") || input.url.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err(Error::Invalid("url: must start with https://cdn.example.com/".to_string()));
    }
    let ans = cx.http.get(&input.url);
    let tok = cx.http.post_form("https://oauth.example.com/token", &[("grant_type", "client_credentials")]);
    Ok(Output {
        final_url: ans.final_url.clone(),
        etag: ans.header("etag").unwrap_or("").to_string(),
        basic_status: tok.status,
    })
}
"#,
    );

    // Script 3: `[effects] env` + `cx.env.get` + UI page with Tailwind class.
    write(
        &dir,
        "scripts/config/show/spec.toml",
        r#"kind = "page"
route = "GET /config"
actor = "public"
title = "Config"

[output]
client_id = "text"

[effects]
env = ["OAUTH_CLIENT_ID"]

[[example]]
name = "reads staged non-secret env var"
env = { OAUTH_CLIENT_ID = "cid_999" }
ok = { client_id = "cid_999" }
html_contains = ["cid_999"]

[[example]]
name = "returns fallback when env var is unset"
ok = { client_id = "unset" }
html_contains = ["unset"]
"#,
    );
    write(
        &dir,
        "scripts/config/show/body.rs",
        r#"pub fn run(cx: &mut Cx, _input: Input) -> Result<Output, Error> {
    let client_id = cx.env.get("OAUTH_CLIENT_ID").unwrap_or("unset").to_string();
    Ok(Output { client_id })
}
"#,
    );
    write(&dir, "scripts/config/show/view.html", r#"<div class="p-4 hidden">{{ client_id }}</div>"#);

    // Run `kumi test` (compiled + interpreter preliminary).
    let out = Command::new(kumi()).args(["test", "--dir", dir.to_str().unwrap()]).env("KUMI_INCREMENTAL", "0").output().unwrap();
    let combined = format!("{}\n{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    assert!(out.status.success(), "kumi test failed:\n{combined}");

    // Verify `[hidden]{display:none!important}` sits outside `@layer base{...}` in compiled CSS.
    let css_dir = dir.join(".kumi/css");
    let css_file = fs::read_dir(&css_dir).unwrap().flatten().map(|e| e.path()).find(|p| p.extension().is_some_and(|e| e == "css")).expect("compiled css file");
    let css = fs::read_to_string(&css_file).unwrap();
    assert!(css.contains("}[hidden]{display:none!important}"), "expected unlayered [hidden] rule right after @layer base: {css}");
    let base_end = css.find("}[hidden]").unwrap();
    assert!(!css[..base_end].contains("[hidden]"), "[hidden] should not be inside @layer base: {css}");

    // Verify `kumi test --quick config/show` exercises `cx.env.get` in the interpreter too.
    let quick = Command::new(kumi()).args(["test", "--quick", "config/show", "--dir", dir.to_str().unwrap()]).output().unwrap();
    let quick_out = format!("{}\n{}", String::from_utf8_lossy(&quick.stdout), String::from_utf8_lossy(&quick.stderr));
    assert!(quick.status.success(), "kumi test --quick failed:\n{quick_out}");
    assert!(!quick_out.contains("not run by the interpreter"), "config/show should run in interpreter:\n{quick_out}");

    // Verify `kumi test scripts/vault/save` normalizes diagnostic-style paths cleanly.
    let by_path =
        Command::new(kumi()).args(["test", "scripts/vault/save/spec.toml", "--dir", dir.to_str().unwrap()]).env("KUMI_INCREMENTAL", "0").output().unwrap();
    let by_path_out = format!("{}\n{}", String::from_utf8_lossy(&by_path.stdout), String::from_utf8_lossy(&by_path.stderr));
    assert!(by_path.status.success() && by_path_out.contains("tests passed"), "scripts/ path filter failed:\n{by_path_out}");
}

#[test]
fn batch8_static_refusals_bearer_later_and_secret_in_env() {
    let dir = tmpkit::own(std::env::temp_dir().join(format!("kumi-batch8-refuse-{}", std::process::id())));
    write(&dir, "kumi.toml", "name = \"refuse\"\nformat = 1\nschema = \"schema.sql\"\n");
    write(&dir, "schema.sql", "CREATE TABLE t (id INTEGER PRIMARY KEY);\n");

    // 1. `cx.http.bearer(...).post_json_later(...)` must fail statically with E042.
    write(
        &dir,
        "scripts/bad/bearer_later/spec.toml",
        r#"kind = "action"
route = "POST /bad/bearer"
actor = "public"

[effects]
http = [{ host = "api.example.com", bearer = true }]

[[example]]
name = "noop"
ok = {}
"#,
    );
    write(
        &dir,
        "scripts/bad/bearer_later/body.rs",
        r#"pub fn run(cx: &mut Cx, _input: Input) -> Result<Output, Error> {
    cx.http.bearer("tok_1").post_json_later("https://api.example.com/v1/reply", "{}");
    Ok(Output {})
}
"#,
    );

    // 2. `[effects] env` overlapping a secret or starting with `KUMI_` must fail with E003.
    write(
        &dir,
        "scripts/bad/env_leak/spec.toml",
        r#"kind = "action"
route = "POST /bad/env"
actor = "public"

[effects]
secrets = ["API_SECRET"]
env = ["API_SECRET", "KUMI_SECRET"]

[[example]]
name = "noop"
ok = {}
"#,
    );
    write(
        &dir,
        "scripts/bad/env_leak/body.rs",
        r#"pub fn run(_cx: &mut Cx, _input: Input) -> Result<Output, Error> {
    Ok(Output {})
}
"#,
    );

    let out = Command::new(kumi()).args(["check", "--dir", dir.to_str().unwrap()]).env("KUMI_INCREMENTAL", "0").output().unwrap();
    let combined = format!("{}\n{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    assert!(!out.status.success(), "expected check to refuse bad scripts:\n{combined}");
    assert!(combined.contains("E042") && combined.contains("post_json_later"), "expected E042 for bearer + post_json_later:\n{combined}");
    assert!(combined.contains("E003") && combined.contains("API_SECRET"), "expected E003 for secret in env:\n{combined}");
    assert!(combined.contains("E003") && combined.contains("KUMI_SECRET"), "expected E003 for KUMI_ in env:\n{combined}");
}
