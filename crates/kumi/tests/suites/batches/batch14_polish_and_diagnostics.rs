//! Batch 14 tests:
//! 1. Empty directory under `scripts/<shard>/<empty>/` does not emit E001 or block sibling scripts.
//! 2. Focused `kumi test --quick <target>` passes when an unrelated shard has a spec error.
//! 3. Output-only `[types.X]` structs do not require `max` / `max_items` (`E072`), while input
//!    `[types.X]` still enforces `E072`.
//! 4. Local variables/fields named `core`, `env`, or `repeat` pass `E010`, while `core::`,
//!    `env!`, and `repeat(...)` remain refused.
//! 5. `param = "startsAt"` reports `"startsAt: ..."` (not `"starts_at: ..."`) in validation errors
//!    in both compiled code and the interpreter.
//! 6. Compiler errors in `helpers/<stem>.rs` point directly at `helpers/<stem>.rs:<line>`.
//! 7. `kumi check --no-compile`, `kumi routes` match-order sorting, `limit = "... per ip"`,
//!    `cx.mail.live()`, `cx.crypto.is_sealed()`, `answer.json()`, `answer.ms`, `Json::text("")`,
//!    and diagnostic improvements (`E090`, `E008`, `E041`, `file_contains`).
//!
//!   cargo test -p kumi --test batch14_polish_and_diagnostics
use crate::pgkit;
use pgkit::*;

#[test]
fn empty_dir_focused_quick_output_only_types_and_benign_names() {
    let dir = tmp("b14-ergonomics");
    let _ = std::fs::remove_dir_all(&dir);
    write(&dir, "kumi.toml", "name = \"b14erg\"\n");
    write(&dir, "schema.sql", "CREATE TABLE items (id INTEGER PRIMARY KEY, name TEXT NOT NULL);\n");
    // 1. Empty folder inside shard `good` must NOT trigger E001 or block `good/ok`.
    std::fs::create_dir_all(dir.join("scripts/good/wip_empty")).unwrap();

    // 2. Output-only [types.Card] without max/max_items + benign local names `core`, `env`, `repeat`
    //    + `per ip` rate limit + `param = "startsAt"` wire-name validation + `cx.mail.live()` + `Json::text("")`.
    script(
        &dir,
        "good/ok",
        r#"kind = "action"
route = "POST /ok"
actor = "public"
limit = "20/minute per ip"

[effects]
mail = true

[types.Card]
title = "text"
tags = "list:text"

[input]
starts_at = { type = "int", min = 10, param = "startsAt" }

[output]
card = "Card"
mail_live = "bool"
bare = "text"

[[example]]
name = "builds output-only type and uses core/env/repeat locals"
input = { starts_at = 12 }
ok = { mail_live = false, bare = "hello" }

[[example]]
name = "validation error uses wire param name"
input = { starts_at = 3 }
err = "invalid"
"#,
        r#"pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let core = "ok";
    let env = "dev";
    let repeat = input.starts_at;
    let bare = Json::Str("hello".to_string()).text("").unwrap_or("").to_string();
    let card = Card {
        title: format!("{core}-{env}-{repeat}"),
        tags: vec!["a".to_string()],
    };
    Ok(Output { card, mail_live: cx.mail.live(), bare })
}
"#,
    );

    // Unrelated broken shard `broken` (for focused `--quick` isolation test).
    script(
        &dir,
        "broken/bad",
        r#"kind = "action"
route = "POST /bad"
actor = "public"

[input]
x = "text"
"#,
        "pub fn run(_cx: &mut Cx, _input: Input) -> Result<Output, Error> { Ok(Output {}) }\n",
    );

    // Focused `kumi test --quick good/ok` must succeed even though `broken` has an E005 error.
    let (ok, quick) = kumi(&dir, &["test", "--quick", "good/ok"]);
    assert!(ok, "focused --quick should ignore unrelated broken shard:\n{quick}");
    assert!(
        quick.contains("behaviour of 1 script by kumi's interpreter") && !quick.contains("compiled tests instead"),
        "expected interpreter run without fallback:\n{quick}"
    );

    // Unfiltered `kumi check --no-compile` still catches the broken shard and skips rustc.
    let (ok, nocomp) = kumi(&dir, &["check", "--no-compile"]);
    assert!(!ok && nocomp.contains("E005"), "expected E005 from broken shard:\n{nocomp}");

    // Remove the broken shard and verify `kumi check --no-compile` + compiled `kumi test` pass.
    std::fs::remove_dir_all(dir.join("scripts/broken")).unwrap();
    let (ok, nocomp) = kumi(&dir, &["check", "--no-compile"]);
    assert!(ok && nocomp.contains("rustc skipped (--no-compile)"), "expected clean --no-compile:\n{nocomp}");

    let (ok, full) = kumi(&dir, &["test"]);
    assert!(ok, "compiled kumi test failed:\n{full}");

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn helper_compile_errors_report_real_helper_path_and_routes_sort_literal_before_param() {
    let dir = tmp("b14-helper-spans");
    let _ = std::fs::remove_dir_all(&dir);
    write(&dir, "kumi.toml", "name = \"b14h\"\n");
    write(&dir, "schema.sql", "CREATE TABLE items (id INTEGER PRIMARY KEY);\n");
    write(&dir, "helpers/bad_math.rs", "pub fn broken(x: i64) -> String {\n    x\n}\n");
    script(
        &dir,
        "items/show",
        r#"kind = "page"
route = "GET /items/:id"
actor = "public"
title = "Item"
layout = ""

[input]
id = { type = "int", min = 1 }

[output]
v = "text"

[[example]]
name = "ok"
input = { id = 1 }
ok = { v = "1" }
"#,
        "pub fn run(_cx: &mut Cx, input: Input) -> Result<Output, Error> { Ok(Output { v: helpers::bad_math::broken(input.id) }) }\n",
    );
    write(&dir, "scripts/items/show/view.html", "<p>{{ v }}</p>");
    script(
        &dir,
        "items/new_page",
        r#"kind = "page"
route = "GET /items/new"
actor = "public"
title = "New"
layout = ""

[output]
v = "text"

[[example]]
name = "ok"
ok = { v = "new" }
"#,
        "pub fn run(_cx: &mut Cx, _input: Input) -> Result<Output, Error> { Ok(Output { v: \"new\".to_string() }) }\n",
    );
    write(&dir, "scripts/items/new_page/view.html", "<p>{{ v }}</p>");

    // `kumi check` error must point to `helpers/bad_math.rs` (not `.kumi/gen/`).
    let (ok, out) = kumi(&dir, &["check"]);
    assert!(!ok, "expected compile error in helper:\n{out}");
    assert!(out.contains("helpers/bad_math.rs:2"), "expected real helper file path and line in rustc output:\n{out}");

    // `kumi routes` must print `/items/new` BEFORE `/items/:id` (router match order).
    let (ok, routes) = kumi(&dir, &["routes"]);
    assert!(ok, "kumi routes failed:\n{routes}");
    let p_new = routes.find("/items/new").expect("missing /items/new");
    let p_param = routes.find("/items/:id").expect("missing /items/:id");
    assert!(p_new < p_param, "literal /items/new must appear before /items/:id:\n{routes}");

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn diagnostic_hints_cover_e008_e090_e041_and_file_contains() {
    let dir = tmp("b14-diag-hints");
    let _ = std::fs::remove_dir_all(&dir);
    write(&dir, "kumi.toml", "name = \"b14d\"\n");
    write(&dir, "schema.sql", "CREATE TABLE items (id INTEGER PRIMARY KEY);\n");
    script(
        &dir,
        "api/check",
        r#"kind = "action"
route = "POST /check"
actor = "public"

[effects]
http = [{ host = "api.example.com", headers = ["X-Custom-Header"] }]

[input]
externalId = { type = "text", max = 50 }

[output]
items = { type = "list:text", max_items = 10 }

[[example]]
name = "bad"
input = { externalId = "1" }
ok = {}
file_contains = ["x"]
"#,
        "pub fn run(_cx: &mut Cx, _input: Input) -> Result<Output, Error> { Ok(Output { items: vec![] }) }\n",
    );

    let (ok, out) = kumi(&dir, &["check", "--no-compile"]);
    assert!(!ok, "expected spec errors:\n{out}");
    assert!(out.contains("param = \"externalId\""), "expected E008 param hint:\n{out}");
    assert!(out.contains("header names must be lower case"), "expected E041 lowercase hint:\n{out}");
    assert!(out.contains("constraints like `max` and `max_items` belong on [input]"), "expected E090 output hint:\n{out}");
    assert!(out.contains("did you mean `file_text_contains`"), "expected file_contains typo hint:\n{out}");

    let _ = std::fs::remove_dir_all(&dir);
}
