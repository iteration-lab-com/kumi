//! Batch 16 integration tests:
//! - Testing power: `fixtures/<name>.sql` with `-- requires:` + `:now`, `ok` row/rows matching,
//!   `json_contains`, `jobs_queued`, webhook `signed_at` & `scheme = "none"`, multi-field failure collection.
//! - CSS & UX: `[ui] lang = "da"`, Tailwind `-inset-*`, `backdrop-blur-2xl`, `scroll-mt-*`,
//!   `underline-offset-*`, `!important`, `group-hover:`, gradients, static CSP inline-script warning.
//! - Code ergonomics: `use helpers::<other>::...;`, action `redirect` using `[input]` field,
//!   `Error::Redirect` on actions.
//! - Built-ins & interpreter parity: `Url::parse`/`.resolve`, `url_encode`/`url_decode`,
//!   `base64_encode`/`base64_decode`, `DateTime::to_iso_ms`, `Json::walk`, `iter_mut()`,
//!   `HashMap::entry().or_insert_with(...)` / `.and_modify(...)`, and `[webhook]` in `--quick`.
//! - CLI polish: `kumi init .` (hyphen normalization), `kumi secrets`, `kumi render`.
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn bin() -> &'static str {
    env!("CARGO_BIN_EXE_kumi")
}

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("kumi_batch16_{name}_{}", std::process::id()));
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
fn testing_power_builtins_webhooks_helpers_redirects_and_cli() {
    let dir = temp_dir("core");
    write(
        &dir,
        "kumi.toml",
        r#"
name = "batch16_app"
format = 1
schema = "schema.sql"
seed = "seed.sql"

[ui]
tailwind = true
lang = "da"
"#,
    );
    write(
        &dir,
        "schema.sql",
        r#"
CREATE TABLE users (
    id INTEGER PRIMARY KEY,
    name TEXT NOT NULL
);
CREATE TABLE items (
    id INTEGER PRIMARY KEY,
    user_id INTEGER NOT NULL REFERENCES users(id),
    slug TEXT NOT NULL,
    title TEXT NOT NULL,
    created_ms INTEGER NOT NULL
);
"#,
    );
    write(
        &dir,
        "seed.sql",
        "INSERT INTO users (id, name) VALUES (1, 'Ada');\nINSERT INTO items (id, user_id, slug, title, created_ms) VALUES (1, 1, 'seed-item', 'Seeded', 1700000000000);\n",
    );
    write(&dir, "fixtures/base_user.sql", "INSERT INTO users (id, name) VALUES (10, 'Freja');\n");
    write(
        &dir,
        "fixtures/fresh_item.sql",
        "-- requires: base_user\nINSERT INTO items (id, user_id, slug, title, created_ms) VALUES (20, 10, 'alpha', 'Alpha', :now);\n",
    );
    write(
        &dir,
        "helpers/fmt.rs",
        r#"
pub fn tag(s: &str) -> String {
    format!("[{s}]")
}
"#,
    );
    write(
        &dir,
        "helpers/wrap.rs",
        r#"
use helpers::fmt::tag;

pub fn label(s: &str) -> String {
    format!("item:{}", tag(s))
}
"#,
    );
    // Job for jobs_queued assertion
    write(
        &dir,
        "scripts/work/notify/spec.toml",
        r#"
kind = "job"

[input]
title = { type = "text", max = 100 }

[output]
ok = "bool"

[[example]]
name = "runs notify job"
input = { title = "Alpha" }
ok = { ok = true }
"#,
    );
    write(
        &dir,
        "scripts/work/notify/body.rs",
        r#"
pub fn run(_cx: &mut Cx, _input: Input) -> Result<Output, Error> {
    Ok(Output { ok: true })
}
"#,
    );
    // Page testing: fixtures/*.sql + -- requires: + :now, ok row/rows matching, json_contains,
    // Url, url_encode/url_decode, base64_encode/base64_decode, DateTime::to_iso_ms, Json::walk,
    // iter_mut, HashMap::entry().or_insert_with + and_modify, helper `use helpers::...`, Tailwind classes
    write(
        &dir,
        "scripts/items/show/spec.toml",
        r#"
kind = "page"
route = "GET /items/:id"
actor = "public"
title = "Item"

[input]
id = { type = "int", min = 1 }

[output]
item = "row?:one"
items = "rows:all"
label = "text"
resolved = "text"
iso = "text"
walked = "text"
counts = "int"

[effects]
read = ["items"]

[query.one]
sql = "SELECT id, slug, title, created_ms FROM items WHERE id = :id"
args = { id = "int" }
returns = "one?"

[query.all]
sql = "SELECT id, slug, title, created_ms FROM items ORDER BY id"
returns = "many"
allow_scan = true

[[example]]
name = "matches row, rows, json_contains, fixtures with requires and :now, and builtins"
now = 1796860800123
fixtures = ["fresh_item"]
input = { id = 20 }
ok = { item = { id = 20, title = "Alpha", created_ms = 1796860800123 }, items = [{ id = 20, slug = "alpha" }], label = "item:[Alpha]", resolved = "https://example.com/a/img.png", iso = "2026-12-10T00:00:00.123Z", walked = "root.k=v", counts = 12 }
json_contains = ["\"title\":\"Alpha\"", "\"resolved\":\"https://example.com/a/img.png\""]
html_contains = ["item:[Alpha]"]
"#,
    );
    write(
        &dir,
        "scripts/items/show/body.rs",
        r#"
pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let item = cx.db.one(input.id)?;
    let items = cx.db.all()?;
    let title = item.as_ref().map(|r| r.title.as_str()).unwrap_or("none");
    let label = helpers::wrap::label(title);

    let enc = url_encode("a b/c");
    let dec = url_decode(&enc).unwrap_or_default();
    let b64 = base64_encode(dec.as_bytes());
    let _back = base64_decode(&b64).unwrap_or_default();

    let resolved = Url::parse("https://example.com/a/b/page.html?x=1")
        .and_then(|u| u.resolve("../img.png"))
        .map(|u| u.as_string())
        .unwrap_or_default();

    let iso = DateTime::from_ms(cx.now).to_iso_ms();

    let mut walked = String::new();
    if let Ok(j) = Json::parse("{\"root\":{\"k\":\"v\"}}") {
        j.walk(|path, node| {
            if let Some(s) = node.as_str() {
                walked = format!("{path}={s}");
            }
        });
    }

    let mut nums = vec![1i64, 2, 3];
    for n in nums.iter_mut() {
        *n = *n * 2;
    }
    let mut map: BTreeMap<String, i64> = BTreeMap::new();
    *map.entry("sum".to_string()).or_insert_with(|| 0i64) += nums.iter().sum::<i64>();
    *map.entry("sum".to_string()).and_modify(|v| *v += 0).or_insert(0) += 0;
    let counts = *map.get("sum").unwrap_or(&0);

    Ok(Output { item, items, label, resolved, iso, walked, counts })
}
"#,
    );
    write(
        &dir,
        "scripts/items/show/view.html",
        r#"<div class="group -inset-2 backdrop-blur-2xl scroll-mt-16 underline-offset-4 !block bg-gradient-to-r from-indigo-500 to-emerald-500"><span class="group-hover:text-blue-600">{{ label }}</span></div>"#,
    );

    // Action testing: redirect using `[input]` field `{slug}`, `jobs_queued`, and `Error::Redirect`
    write(
        &dir,
        "scripts/items/go/spec.toml",
        r#"
kind = "action"
route = "POST /items/go"
actor = "public"
redirect = "/items/{slug}"

[input]
slug = { type = "text", min = 1, max = 50 }
title = { type = "text", min = 1, max = 50 }

[output]
queued = "bool"

[effects]
jobs = ["work/notify"]

[[example]]
name = "queues job and asserts jobs_queued"
input = { slug = "alpha", title = "Alpha" }
ok = { queued = true }
jobs = 1
jobs_queued = [{ script = "work/notify", contains = ["Alpha"], lacks = ["secret"], key = "k-alpha" }]
"#,
    );
    write(
        &dir,
        "scripts/items/go/body.rs",
        r#"
pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    cx.jobs.work_notify_once(0, &format!("k-{}", input.slug), &input.title);
    Ok(Output { queued: true })
}
"#,
    );

    // Action with conditional Error::Redirect (no static redirect)
    write(
        &dir,
        "scripts/items/bounce/spec.toml",
        r#"
kind = "action"
route = "POST /items/bounce"
actor = "public"

[input]
to = { type = "text", min = 1, max = 100 }

[output]
done = "bool"

[[example]]
name = "returns conditional redirect from action"
input = { to = "/next" }
err = "redirect"
headers_contain = ["location: /next"]
"#,
    );
    write(
        &dir,
        "scripts/items/bounce/body.rs",
        r#"
pub fn run(_cx: &mut Cx, input: Input) -> Result<Output, Error> {
    if input.to.starts_with('/') {
        return Err(Error::Redirect(input.to));
    }
    Ok(Output { done: true })
}
"#,
    );

    // Signed webhook testing `signed_at` stale rejection (both compiled & --quick!)
    write(
        &dir,
        "scripts/hooks/stripe/spec.toml",
        r#"
kind = "action"
route = "POST /hooks/stripe"
actor = "public"

[webhook]
scheme = "stripe"
secret = "STRIPE_WH_SECRET"
tolerance = 300

[output]
evt = "text"

[[example]]
name = "accepts fresh signed webhook"
now = 1700000500000
payload = '{"id":"evt_fresh"}'
signed_at = 1700000490
ok = { evt = "evt_fresh" }

[[example]]
name = "rejects stale signed webhook via signed_at"
now = 1700000500000
payload = '{"id":"evt_stale"}'
signed_at = 1700000000
err = "unauthorized"
"#,
    );
    write(
        &dir,
        "scripts/hooks/stripe/body.rs",
        r#"
pub fn run(cx: &mut Cx, _input: Input) -> Result<Output, Error> {
    let evt: String = cx.payload.text("id").unwrap_or_default();
    Ok(Output { evt })
}
"#,
    );

    // Unsigned webhook (`scheme = "none"`, no secret needed)
    write(
        &dir,
        "scripts/hooks/inbound/spec.toml",
        r#"
kind = "action"
route = "POST /hooks/inbound"
actor = "public"

[webhook]
scheme = "none"

[output]
sender = "text"

[[example]]
name = "accepts unsigned webhook payload"
payload = '{"from":"bot@example.com"}'
ok = { sender = "bot@example.com" }
"#,
    );
    write(
        &dir,
        "scripts/hooks/inbound/body.rs",
        r#"
pub fn run(cx: &mut Cx, _input: Input) -> Result<Output, Error> {
    let sender: String = cx.payload.text("from").unwrap_or_default();
    Ok(Output { sender })
}
"#,
    );

    // 1. Run `kumi test --quick` (interpreter + compiler check)
    let quick = run_kumi(&dir, &["test", "--quick"]);
    let qout = format!("{}\n{}", String::from_utf8_lossy(&quick.stdout), String::from_utf8_lossy(&quick.stderr));
    assert!(quick.status.success(), "kumi test --quick failed:\n{qout}");
    assert!(!qout.contains("not run"), "all Batch 16 scripts (incl. webhooks, Url, iter_mut, entry) should run in interpreter:\n{qout}");

    // 2. Run compiled `kumi test`
    let compiled = run_kumi(&dir, &["test"]);
    let cout = format!("{}\n{}", String::from_utf8_lossy(&compiled.stdout), String::from_utf8_lossy(&compiled.stderr));
    assert!(compiled.status.success(), "kumi test failed:\n{cout}");

    // 3. Test `kumi secrets --json`
    let sec = run_kumi(&dir, &["secrets", "--json"]);
    let sout = String::from_utf8_lossy(&sec.stdout);
    assert!(sec.status.success(), "kumi secrets failed: {}", String::from_utf8_lossy(&sec.stderr));
    assert!(sout.contains("\"STRIPE_WH_SECRET\""), "expected STRIPE_WH_SECRET in secrets output:\n{sout}");
    assert!(!sout.contains("hooks/inbound"), "scheme = none should not require a secret:\n{sout}");

    // 4. Test `kumi render items/show --input '{"id":1}'`
    let rend = run_kumi(&dir, &["render", "items/show", "--input", r#"{"id":1}"#]);
    let rout = String::from_utf8_lossy(&rend.stdout);
    assert!(rend.status.success(), "kumi render failed: {}", String::from_utf8_lossy(&rend.stderr));
    assert!(rout.contains("item:[Seeded]"), "expected rendered HTML with Seeded:\n{rout}");

    // 5. Test `kumi init .` with hyphenated directory name -> normalized snake_case in kumi.toml
    let dot_dir = temp_dir("my-cool-app");
    let init_out = run_kumi(&dot_dir, &["init", "."]);
    assert!(init_out.status.success(), "kumi init . failed: {}", String::from_utf8_lossy(&init_out.stderr));
    let manifest = fs::read_to_string(dot_dir.join("kumi.toml")).unwrap();
    assert!(manifest.contains("name = \"kumi_batch16_my_cool_app_"), "expected normalized snake_case app name:\n{manifest}");

    // 6. Test multi-field failure collection (break two fields in items/show and verify BOTH appear)
    let broken_spec = fs::read_to_string(dir.join("scripts/items/show/spec.toml"))
        .unwrap()
        .replace("counts = 12", "counts = 999")
        .replace("walked = \"root.k=v\"", "walked = \"wrong\"");
    write(&dir, "scripts/items/show/spec.toml", &broken_spec);
    let fail_quick = run_kumi(&dir, &["test", "--quick", "items/show"]);
    let fout = format!("{}\n{}", String::from_utf8_lossy(&fail_quick.stdout), String::from_utf8_lossy(&fail_quick.stderr));
    assert!(!fail_quick.status.success());
    assert!(fout.contains("output `walked`") && fout.contains("output `counts`"), "expected BOTH failing fields in one failure:\n{fout}");

    let _ = fs::remove_dir_all(&dir);
    let _ = fs::remove_dir_all(&dot_dir);
}
