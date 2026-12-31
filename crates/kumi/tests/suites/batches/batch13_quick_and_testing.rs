//! Batch 13 tests:
//! 1. `kumi test --quick` runs pure `helpers::*` functions (including timezone helpers,
//!    cross-helper `super::*` calls, helper consts/structs, and function values) without
//!    falling back to compiled tests.
//! 2. `kumi test --quick` infers `unwrap_or_default()` targets from `Input`, query rows,
//!    `cx.env.get(..)`, `parse::<T>()`, `as_deref()`, and helper return types.
//! 3. `kumi test --quick` surfaces compiler errors cleanly right above `the code is not valid`.
//! 4. `cache_hit = true` / `false` in `[[example]]` verifies cache roundtrip + byte equality
//!    against fresh render + ETag/304 (and catches non-deterministic cached pages) in both
//!    `--quick` and compiled `kumi test`.
//! 5. Per-recipient `mail = [{ to = "...", subject = "...", contains = [...], lacks = [...] }]`
//!    in both `--quick` and compiled `kumi test`.
//!
//!   cargo test -p kumi --test batch13_quick_and_testing
use crate::pgkit;
use pgkit::*;

#[test]
fn quick_runs_pure_helpers_tz_and_unwrap_or_default_without_fallback() {
    let dir = tmp("b13-quick-helpers");
    let _ = std::fs::remove_dir_all(&dir);
    write(&dir, "kumi.toml", "name = \"b13quick\"\n");
    write(&dir, "schema.sql", "CREATE TABLE items (id INTEGER PRIMARY KEY, label TEXT, amount INTEGER);\n");
    write(
        &dir,
        "helpers/fmt_dk.rs",
        r#"
pub const TZ: &str = "Europe/Copenhagen";

pub struct MoneyTag {
    pub label: String,
    pub total: i64,
}

pub fn offset_mins(ms: i64) -> i64 {
    tz_offset_mins(TZ, ms).unwrap_or(60)
}

pub fn day_of(ms: i64) -> Date {
    Date::from_ms(ms.saturating_add(offset_mins(ms) * 60_000))
}

pub fn start_of(day: Date) -> i64 {
    match DateTime::from_tz_local(day.year(), day.month(), day.day(), 0, 0, 0, TZ) {
        Some(t) => t.ms(),
        None => day.start_ms() - 3_600_000,
    }
}

pub fn day_start_text(text: &str) -> Option<i64> {
    Date::parse(text.trim()).map(start_of)
}

pub fn ymd_hm(ms: i64) -> String {
    DateTime::from_ms(ms).in_offset(offset_mins(ms)).format_ymd_hm()
}

pub fn kr(amount: i64) -> String {
    format!("{amount} kr.")
}
"#,
    );
    write(
        &dir,
        "helpers/summary.rs",
        r#"
pub fn format_tag(label: &str, amount: i64) -> String {
    let tag = helpers::fmt_dk::MoneyTag { label: label.to_string(), total: amount };
    format!("{}: {}", tag.label, helpers::fmt_dk::kr(tag.total))
}
"#,
    );
    script(
        &dir,
        "shop/quote",
        r#"kind = "action"
route = "POST /quote"
actor = "public"

[effects]
read = ["items"]
env = ["SITE_PREFIX"]

[input]
item_id = { type = "int", min = 1 }
note = { type = "text?", max = 200 }
day = { type = "text?", max = 20 }

[query.find_item]
sql = "SELECT label, amount FROM items WHERE id = :id"
args = { id = "int" }
returns = "one?"

[output]
summary = "text"
when = "text"
day_ms = "int"
parsed = "int"

[[example]]
name = "formats via helpers and infers unwrap_or_default"
seed = "INSERT INTO items (id, label, amount) VALUES (1, NULL, NULL);"
now = 1783157400000
env = { SITE_PREFIX = "DK" }
input = { item_id = 1, day = "2026-07-04" }
ok = { summary = "DK|unnamed: 0 kr.", when = "2026-07-04 11:30", day_ms = 1783116000000, parsed = 0 }
"#,
        r#"pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let row = cx.db.find_item(input.item_id)?;
    let prefix = cx.env.get("SITE_PREFIX").unwrap_or_default();
    let note = input.note.as_deref().unwrap_or_default();
    let label = match &row {
        Some(r) => {
            let l = r.label.clone().unwrap_or_default();
            if l.is_empty() { "unnamed".to_string() } else { l }
        }
        None => "missing".to_string(),
    };
    let amount = match &row {
        Some(r) => r.amount.unwrap_or_default(),
        None => 0,
    };
    let day_ms = input.day.as_deref().and_then(helpers::fmt_dk::day_start_text).unwrap_or_default();
    let parsed = note.parse::<i64>().unwrap_or_default();
    let summary = format!("{prefix}|{}", helpers::summary::format_tag(&label, amount));
    let when = helpers::fmt_dk::ymd_hm(cx.now);
    let _ld = Json::Obj(vec![("when", Json::Str(when.clone()))].into_iter().map(|(k, v)| (k.to_string(), v)).collect()).to_text();
    Ok(Output { summary, when, day_ms, parsed })
}
"#,
    );

    let (ok, quick) = kumi(&dir, &["test", "--quick"]);
    assert!(ok, "kumi test --quick failed:\n{quick}");
    assert!(
        quick.contains("behaviour of 1 script by kumi's interpreter") && !quick.contains("compiled tests instead"),
        "expected interpreter to run script with pure helpers and unwrap_or_default without fallback:\n{quick}"
    );

    let (ok, full) = kumi(&dir, &["test"]);
    assert!(ok, "kumi test failed:\n{full}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn quick_prints_compiler_error_right_above_not_valid() {
    let dir = tmp("b13-quick-compile-err");
    let _ = std::fs::remove_dir_all(&dir);
    write(&dir, "kumi.toml", "name = \"b13cerr\"\n");
    write(&dir, "schema.sql", "CREATE TABLE items (id INTEGER PRIMARY KEY, n INTEGER);\n");
    script(
        &dir,
        "shop/broken",
        r#"kind = "action"
route = "POST /broken"
actor = "public"

[effects]
read = ["items"]

[query.find]
sql = "SELECT n FROM items WHERE id = 1"
returns = "one?"

[output]
text = "text"

[[example]]
name = "ok"
seed = "INSERT INTO items (id, n) VALUES (1, 5);"
ok = { text = "5" }
"#,
        r#"pub fn run(cx: &mut Cx, _input: Input) -> Result<Output, Error> {
    let row = cx.db.find()?;
    let n = row.map(|r| r.n);
    // Intentional type error: `Option<Option<i64>>` does not implement `Display`.
    Ok(Output { text: format!("{n}") })
}
"#,
    );

    let (ok, out) = kumi(&dir, &["test", "--quick"]);
    assert!(!ok, "expected failure:\n{out}");
    let err_pos = out.find("doesn't implement `std::fmt::Display`").or_else(|| out.find("error[E0277]"));
    let invalid_pos = out.find("kumi test --quick: the code is not valid");
    assert!(err_pos.is_some() && invalid_pos.is_some(), "expected rustc error and not-valid line:\n{out}");
    assert!(err_pos.unwrap() < invalid_pos.unwrap(), "rustc error must appear before the not-valid line:\n{out}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn cache_hit_and_per_recipient_mail_work_in_both_engines() {
    let dir = tmp("b13-cache-and-mail");
    let _ = std::fs::remove_dir_all(&dir);
    write(&dir, "kumi.toml", "name = \"b13cm\"\n");
    write(&dir, "schema.sql", "CREATE TABLE posts (id INTEGER PRIMARY KEY, title TEXT NOT NULL);\n");
    write(&dir, "layouts/site.html", "<!doctype html><html><head><title>{{ title }}</title></head><body>{{ content }}</body></html>");
    script(
        &dir,
        "site/home",
        r#"kind = "page"
route = "GET /"
actor = "public"
title = "Home"
layout = "site"
cache = { until = "day", tz = "Europe/Copenhagen" }

[effects]
read = ["posts"]

[query.list]
sql = "SELECT id, title FROM posts ORDER BY id"
returns = "many"
allow_scan = true

[output]
posts = "rows:list"

[[example]]
name = "anonymous visitor hits response cache"
seed = "INSERT INTO posts (id, title) VALUES (1, 'Hello Kumi');"
now = 1796900000000
ok = { posts = 1 }
html_contains = ["Hello Kumi"]
cache_hit = true

[[example]]
name = "signed-in visitor bypasses response cache"
seed = "INSERT INTO posts (id, title) VALUES (1, 'Hello Kumi');"
actor = { id = 7, role = "user" }
ok = { posts = 1 }
html_contains = ["Hello Kumi"]
cache_hit = false
"#,
        r#"pub fn run(cx: &mut Cx, _input: Input) -> Result<Output, Error> {
    let posts = cx.db.list()?;
    Ok(Output { posts })
}
"#,
    );
    write(&dir, "scripts/site/home/view.html", "<ul>{% for p in posts %}<li>{{ p.title }}</li>{% end %}</ul>");

    script(
        &dir,
        "billing/dunning",
        r#"kind = "action"
route = "POST /dunning"
actor = "public"

[effects]
mail = true

[input]
client_email = { type = "text", max = 200 }
agency_email = { type = "text", max = 200 }

[output]
ok = "bool"

[[example]]
name = "mails client and agency with distinct messages"
input = { client_email = "client@example.com", agency_email = "agency@example.com" }
ok = { ok = true }
mails = 2
mail = [
  { to = "client@example.com", subject = "Betaling fejlede", contains = ["Kontakt dit bureau"], lacks = ["Opdater kort"] },
  { to = "agency@example.com", subject = "Kort skal opdateres", contains = ["Opdater kort"], lacks = ["Kontakt dit bureau"] },
]
"#,
        r#"pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    cx.mail.send(&input.client_email, "Betaling fejlede", "Kontakt dit bureau for hjælp.");
    cx.mail.send(&input.agency_email, "Kort skal opdateres", "Opdater kort i faktureringen.");
    Ok(Output { ok: true })
}
"#,
    );

    for args in [&["test", "--quick"][..], &["test"][..]] {
        let (ok, out) = kumi(&dir, args);
        assert!(ok, "kumi {args:?} failed:\n{out}");
        if args.contains(&"--quick") {
            assert!(
                out.contains("behaviour of 2 scripts by kumi's interpreter") && !out.contains("compiled tests instead"),
                "both scripts should run in interpreter:\n{out}"
            );
        }
    }

    // Negative check: swapped per-recipient assertion MUST fail in both engines!
    write(
        &dir,
        "scripts/billing/dunning/spec.toml",
        r#"kind = "action"
route = "POST /dunning"
actor = "public"

[effects]
mail = true

[input]
client_email = { type = "text", max = 200 }
agency_email = { type = "text", max = 200 }

[output]
ok = "bool"

[[example]]
name = "fails when wrong recipient has text"
input = { client_email = "client@example.com", agency_email = "agency@example.com" }
ok = { ok = true }
mails = 2
mail = [
  { to = "client@example.com", contains = ["Opdater kort"] },
]
"#,
    );
    for args in [&["test", "--quick", "billing/dunning"][..], &["test", "billing/dunning"][..]] {
        let (ok, out) = kumi(&dir, args);
        assert!(
            !ok && out.contains("no queued mail matched mail check") && out.contains("client@example.com"),
            "expected per-recipient mail failure for {args:?}:\n{out}"
        );
    }

    let _ = std::fs::remove_dir_all(&dir);
}
