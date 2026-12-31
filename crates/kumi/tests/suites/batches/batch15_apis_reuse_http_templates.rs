//! Batch 15 integration tests:
//! - JSON-default GET pages (`format = "json"`), `omit_none = true`, wire `param` on `[output]`/`[types.*]`,
//!   declarative `cors`, and shared `types.toml` + `queries.toml` (`use = "..."`).
//! - Outbound HTTP: `raw_authorization = true` (`cx.http.authorization`), per-header secret fallback,
//!   `upgrade_http = true` under `"*"`, and dev-only `KUMI_HTTP_ROUTE` guards.
//! - `[api_keys]` `cx.api_key` (`id`, `scope`) + `limit = "... per key"` / `"per input.<field>"`.
//! - Templates & `[locale]`: `form_shown`, `{% else if %}`, `| json_str`, `| number`,
//!   dynamic nested form refill `form.qs[q.idx].text`, and `[locale]` formatting in both engines.
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn bin() -> &'static str {
    env!("CARGO_BIN_EXE_kumi")
}

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("kumi_batch15_{name}_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn write(base: &Path, rel: &str, content: &str) {
    let p = base.join(rel);
    if let Some(parent) = p.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(p, content).unwrap();
}

fn run_kumi(dir: &Path, args: &[&str]) -> std::process::Output {
    Command::new(bin()).current_dir(dir).args(args).output().unwrap()
}

#[test]
fn shared_types_queries_json_page_omit_none_param_and_cors() {
    let dir = temp_dir("apis_reuse");
    write(
        &dir,
        "kumi.toml",
        r#"
name = "api_app"
format = 1
schema = "schema.sql"

[api_keys]
query = "SELECT user_id, role, id, scope FROM api_keys WHERE key_hash = :key_hash AND revoked_ms IS NULL"
"#,
    );
    write(
        &dir,
        "schema.sql",
        r#"
CREATE TABLE items (
    id INTEGER PRIMARY KEY,
    title TEXT NOT NULL,
    note TEXT
);
CREATE TABLE api_keys (
    id INTEGER PRIMARY KEY,
    user_id INTEGER NOT NULL,
    role TEXT NOT NULL,
    scope TEXT NOT NULL,
    key_hash TEXT NOT NULL UNIQUE,
    revoked_ms INTEGER
);
"#,
    );
    write(
        &dir,
        "types.toml",
        r#"
[ItemDto]
id = "int"
kind = { type = "text", max = 40, param = "type" }
note = { type = "text?", max = 200 }
"#,
    );
    write(
        &dir,
        "queries.toml",
        r#"
[item_by_id]
sql = "SELECT id, title, note FROM items WHERE id = :id"
args = { id = "int" }
returns = "one?"
"#,
    );
    // JSON-default GET page with shared type, shared query, omit_none, output param, and CORS.
    write(
        &dir,
        "scripts/api/get_item/spec.toml",
        r#"
kind = "page"
route = "GET /v1/items/:id"
actor = "user"
format = "json"
omit_none = true
cors = ["https://app.example.com"]
limit = "5/minute per key"

[input]
id = "int"

[output]
kind = { type = "text", param = "type" }
item = "ItemDto?"
scope_seen = "text?"

[effects]
read = ["items"]

[query.find]
use = "item_by_id"

[[example]]
name = "reads item with api key scope"
seed = "INSERT INTO items (id, title, note) VALUES (1, 'Alpha', NULL)"
api_key = { id = 9, scope = "read" }
input = { id = 1 }
ok = { kind = "envelope", scope_seen = "read", item = { id = 1, type = "Alpha" } }

[[example]]
name = "rejects missing scope"
api_key = { id = 9, scope = "none" }
input = { id = 1 }
err = "forbidden"
"#,
    );
    write(
        &dir,
        "scripts/api/get_item/body.rs",
        r#"
pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let scope_seen = match &cx.api_key {
        Some(k) if k.scope == "none" => return Err(Error::Forbidden),
        Some(k) => Some(k.scope.clone()),
        None => None,
    };
    let row = cx.db.find(input.id)?;
    let item = row.map(|r| ItemDto { id: r.id, kind: r.title, note: r.note });
    Ok(Output { kind: "envelope".to_string(), item, scope_seen })
}
"#,
    );
    // Action using per input.email rate limit + outbound HTTP raw_authorization + header override + upgrade_http.
    write(
        &dir,
        "scripts/api/sync/spec.toml",
        r#"
kind = "action"
route = "POST /v1/sync"
actor = "public"
cors = "*"
limit = "3/minute per input.email"

[input]
email = { type = "text", max = 120 }
api_tok = { type = "text", max = 80 }
source_url = { type = "text", max = 200 }

[output]
raw_ok = "bool"
upgraded_ok = "bool"
fallback_ok = "bool"

[effects]
http = [
  { host = "api.livestorm.co", raw_authorization = true },
  { host = "open.tiktokapis.com", secret = "TIKTOK_KEY", header = "access-token", headers = ["access-token"], optional = true },
  { host = "*", upgrade_http = true }
]

[[example]]
name = "sends raw authorization, overrides custom secret header, and upgrades http under star"
input = { email = "ada@example.com", api_tok = "ls_key_123", source_url = "http://feeds.example.org/events" }
http = [
  { status = 200, body = "{}" },
  { status = 200, body = "{}" },
  { status = 200, body = "{}" },
  { status = 200, body = "{}" }
]
ok = { raw_ok = true, upgraded_ok = true, fallback_ok = true }
http_sent = 4
http_contains = [
  "authorization: ls_key_123",
  "access-token: per_account_tok",
  "access-token: <TIKTOK_KEY>",
  "GET https://feeds.example.org/events"
]
"#,
    );
    write(
        &dir,
        "scripts/api/sync/body.rs",
        r#"
pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let a = cx.http.authorization(&input.api_tok).get("https://api.livestorm.co/v1/events");
    let b = cx.http.header("access-token", "per_account_tok").get("https://open.tiktokapis.com/v2/user");
    let c = cx.http.get("https://open.tiktokapis.com/v2/fallback");
    let d = cx.http.get(&input.source_url);
    Ok(Output { raw_ok: a.ok(), upgraded_ok: d.ok(), fallback_ok: b.ok() && c.ok() })
}
"#,
    );

    let out = run_kumi(&dir, &["test"]);
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "kumi test failed:\nSTDOUT:\n{stdout}\nSTDERR:\n{stderr}");

    // Also verify `kumi check` refuses `cx.http.authorization(..).post_json_later(..)` with E042.
    write(
        &dir,
        "scripts/api/bad_auth_later/spec.toml",
        r#"
kind = "action"
route = "POST /v1/bad"
actor = "public"

[input]
tok = { type = "text", max = 80 }

[output]
ok = "bool"

[effects]
http = [{ host = "api.livestorm.co", raw_authorization = true }]

[[example]]
name = "bad"
input = { tok = "abc" }
ok = { ok = true }
"#,
    );
    write(
        &dir,
        "scripts/api/bad_auth_later/body.rs",
        r#"
pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    cx.http.authorization(&input.tok).post_json_later("https://api.livestorm.co/v1/events", "{}");
    Ok(Output { ok: true })
}
"#,
    );
    let bad = run_kumi(&dir, &["check", "--no-compile"]);
    let bad_out = format!("{}{}", String::from_utf8_lossy(&bad.stdout), String::from_utf8_lossy(&bad.stderr));
    assert!(!bad.status.success() && bad_out.contains("E042"), "expected E042 for authorization+post_json_later:\n{bad_out}");

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn templates_else_if_form_shown_dynamic_refill_json_str_and_locale_both_engines() {
    let dir = temp_dir("templates_locale");
    write(
        &dir,
        "kumi.toml",
        r#"
name = "dk_app"
format = 1
schema = "schema.sql"

[locale]
time_zone = "Europe/Copenhagen"
decimal = ","
thousands = "."
currency_suffix = " kr."
date_format = "dd.MM.yyyy"
"#,
    );
    write(&dir, "schema.sql", "CREATE TABLE items (id INTEGER PRIMARY KEY, name TEXT NOT NULL);\n");
    write(
        &dir,
        "types.toml",
        r#"
[Question]
idx = "int"
text = { type = "text", min = 2, max = 100 }
"#,
    );
    write(
        &dir,
        "scripts/quiz/edit/spec.toml",
        r#"
kind = "page"
route = "GET /quiz"
actor = "public"
title = "Quiz"

[input]

[output]
tier = "text"
price_cents = "int"
attendees = "int"
starts_ms = "int"
headline = "text"
default_email = "text"
qs = "list:Question"

[[example]]
name = "renders locale formatting, else-if, json_str, and initial default email"
input = {}
ok = { tier = "pro" }
html_contains = [
  "PRO-TIER",
  "1.234,50 kr.",
  "12.345",
  "04.07.2026 11:30",
  "\"He said \\\"hi\\\" <\\/script>\"",
  "value=\"saved@example.dk\""
]
html_lacks = ["FREE-TIER", "BASIC-TIER"]
"#,
    );
    write(
        &dir,
        "scripts/quiz/edit/body.rs",
        r#"
pub fn run(_cx: &mut Cx, _input: Input) -> Result<Output, Error> {
    Ok(Output {
        tier: "pro".to_string(),
        price_cents: 123_450,
        attendees: 12_345,
        // 2026-07-04 09:30 UTC -> 2026-07-04 11:30 CEST (Europe/Copenhagen UTC+2)
        starts_ms: DateTime::from_local(2026, 7, 4, 9, 30, 0, 0).unwrap_or(DateTime::from_ms(0)).ms(),
        headline: "He said \"hi\" </script>".to_string(),
        default_email: "saved@example.dk".to_string(),
        qs: vec![
            Question { idx: 0, text: "First".to_string() },
            Question { idx: 1, text: "Second".to_string() },
        ],
    })
}
"#,
    );
    write(
        &dir,
        "scripts/quiz/edit/view.html",
        r#"
<div>
  {% if tier == "free" %}FREE-TIER{% else if tier == "basic" %}BASIC-TIER{% else if tier == "pro" %}PRO-TIER{% else %}OTHER{% end %}
  <span>{{ price_cents | money }}</span>
  <span>{{ attendees | number }}</span>
  <span>{{ starts_ms | datetime }}</span>
  <script type="application/ld+json">{"headline":{{ headline | json_str }}}</script>
  <input name="email" value="{% if form_shown %}{{ form.email }}{% else %}{{ default_email }}{% end %}">
  {% for q in qs %}
    <input name="qs[{{ q.idx }}].text" value="{% if form_shown %}{{ form.qs[q.idx].text }}{% else %}{{ q.text }}{% end %}">
  {% end %}
</div>
"#,
    );
    write(
        &dir,
        "scripts/quiz/save/spec.toml",
        r#"
kind = "action"
route = "POST /quiz"
actor = "public"
form = "quiz/edit"

[input]
email = { type = "text?", max = 120 }
qs = { type = "list:Question", min_items = 1, max_items = 10 }

[output]
saved = "bool"

[errors]
rejected = 422

[[example]]
name = "cleared email stays empty on form_shown and dynamic nested refill renders typed values"
input = { email = "", qs = [{ idx = 0, text = "Updated Q0" }, { idx = 1, text = "Updated Q1" }] }
err = "rejected"
html_contains = ["value=\"\"", "value=\"Updated Q0\"", "value=\"Updated Q1\""]
html_lacks = ["value=\"saved@example.dk\""]
"#,
    );
    write(
        &dir,
        "scripts/quiz/save/body.rs",
        r#"
pub fn run(_cx: &mut Cx, _input: Input) -> Result<Output, Error> {
    Err(Error::Rejected)
}
"#,
    );

    // Run BOTH compiled tests AND interpreter (`--quick`) to verify 100% engine parity!
    let quick = run_kumi(&dir, &["test", "--quick"]);
    let q_out = format!("{}{}", String::from_utf8_lossy(&quick.stdout), String::from_utf8_lossy(&quick.stderr));
    assert!(quick.status.success(), "kumi test --quick failed:\n{q_out}");

    let full = run_kumi(&dir, &["test"]);
    let f_out = format!("{}{}", String::from_utf8_lossy(&full.stdout), String::from_utf8_lossy(&full.stderr));
    assert!(full.status.success(), "kumi test failed:\n{f_out}");

    let _ = fs::remove_dir_all(&dir);
}
