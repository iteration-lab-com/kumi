//! Tests for agent ergonomics improvements:
//! - `[examples]` script-level defaults (`seed`, `fixtures`, `actor`, `anonymous`, `now`)
//! - `json_contains` with `err` (compiled + interpreter parity)
//! - `kumi show all` compact project overview
//! - multi-topic `kumi docs <t1> <t2>`
use std::fs;
use std::path::Path;
use std::process::Command;

fn kumi(dir: &Path, args: &[&str]) -> (bool, String, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_kumi")).current_dir(dir).args(args).output().expect("run kumi");
    (out.status.success(), String::from_utf8_lossy(&out.stdout).into_owned(), String::from_utf8_lossy(&out.stderr).into_owned())
}

#[test]
fn examples_defaults_and_json_contains_on_err_match_across_engines() {
    let dir = std::env::temp_dir().join(format!("kumi-agent-ergo-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(dir.join("scripts/items/get")).unwrap();

    fs::write(
        dir.join("kumi.toml"),
        r#"name = "ergo_demo"
format = 1
schema = "schema.sql"
seed = "seed.sql"

[fixtures]
base = "INSERT INTO items (id, owner_id, title) VALUES (1, 7, 'Alpha');"
"#,
    )
    .unwrap();

    fs::write(
        dir.join("schema.sql"),
        r#"CREATE TABLE items (
  id INTEGER PRIMARY KEY,
  owner_id INTEGER NOT NULL,
  title TEXT NOT NULL
);
CREATE INDEX items_owner_idx ON items(owner_id);
"#,
    )
    .unwrap();

    fs::write(dir.join("seed.sql"), "INSERT INTO items (id, owner_id, title) VALUES (1, 1, 'Seeded');\n").unwrap();

    fs::write(
        dir.join("scripts/items/get/spec.toml"),
        r#"kind = "action"
route = "POST /items/:id/touch"
actor = "user"
doc = "Read and return an owned item."

[input]
id = { type = "int", min = 1 }

[output]
id = "int"
title = "text"
seen_at = "int"

[errors]
not_found = { status = 404, message = "Item does not exist." }

[effects]
read = ["items"]

[query.item]
sql = "SELECT id, title FROM items WHERE id = :id AND owner_id = :owner_id"
args = { id = "int", owner_id = "int" }
returns = "one?"

[examples]
fixtures = ["base"]
seed = "INSERT INTO items (id, owner_id, title) VALUES (2, 7, 'Beta');"
actor = { id = 7, role = "user" }
now = 1800000000000

[[example]]
name = "inherits fixture, seed, actor and now"
input = { id = 2 }
ok = { id = 2, title = "Beta", seen_at = 1800000000000 }

[[example]]
name = "other actor gets json error checked by json_contains"
actor = { id = 9, role = "user" }
input = { id = 1 }
err = "not_found"
json_contains = ["\"error\":\"not_found\"", "Item does not exist."]

[[example]]
name = "anonymous overrides default actor"
anonymous = true
input = { id = 1 }
err = "unauthorized"
json_contains = ["\"error\":\"unauthorized\""]
"#,
    )
    .unwrap();

    fs::write(
        dir.join("scripts/items/get/body.rs"),
        r#"pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let row = cx.db.item(input.id, cx.actor.id)?.ok_or(Error::NotFound)?;
    Ok(Output { id: row.id, title: row.title, seen_at: cx.now })
}
"#,
    )
    .unwrap();

    // 1. Both compiled tests and interpreter (--quick) must pass and agree.
    let (ok, out, err) = kumi(&dir, &["test", "--quick"]);
    assert!(ok, "quick test failed:\nstdout:\n{out}\nstderr:\n{err}");

    let (ok, out, err) = kumi(&dir, &["test"]);
    assert!(ok, "compiled test failed:\nstdout:\n{out}\nstderr:\n{err}");

    let (ok, out, err) = kumi(&dir, &["engines", "--json"]);
    assert!(ok, "engines failed:\nstdout:\n{out}\nstderr:\n{err}");
    assert!(out.contains("\"different\":[]"), "engine mismatch:\n{out}");

    // 2. `kumi show all` prints kumi.toml, schema.sql, and a small app's scripts in full.
    let (ok, out, err) = kumi(&dir, &["show", "all"]);
    assert!(ok, "show all failed:\nstdout:\n{out}\nstderr:\n{err}");
    assert!(out.contains("=== kumi.toml ==="), "{out}");
    assert!(out.contains("=== schema.sql ==="), "{out}");
    assert!(out.contains("=== scripts/items/get/spec.toml ===") && out.contains("route = \"POST /items/:id/touch\""), "{out}");
    assert!(out.contains("=== scripts/items/get/body.rs ===") && out.contains("cx.db.item(input.id, cx.actor.id)"), "{out}");

    // 3. Multi-topic `kumi docs` returns all requested topics in one call.
    let (ok, out, err) = kumi(&dir, &["docs", "input", "query", "errors"]);
    assert!(ok, "multi-topic docs failed:\nstdout:\n{out}\nstderr:\n{err}");
    assert!(out.contains("---"), "expected topic separator in:\n{out}");
    assert!(out.contains("[input]") && out.contains("[query.") && out.contains("[errors]"), "{out}");

    let _ = fs::remove_dir_all(&dir);
}

/// `[examples] anonymous = true`: every example is made by nobody, except one that names a caller.
#[test]
fn examples_can_be_anonymous_by_default() {
    let dir = std::env::temp_dir().join(format!("kumi-agent-anon-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(dir.join("scripts/who/am_i")).unwrap();
    fs::write(dir.join("kumi.toml"), "name = \"anon_demo\"\nformat = 1\nschema = \"schema.sql\"\n").unwrap();
    fs::write(dir.join("schema.sql"), "CREATE TABLE notes (id INTEGER PRIMARY KEY);\n").unwrap();
    let spec = r#"kind = "action"
route = "POST /who"
actor = "user"
doc = "Say who is calling."

[input]

[output]
id = "int"

[examples]
anonymous = true

[[example]]
name = "nobody"
input = {}
err = "unauthorized"

[[example]]
name = "someone after all"
actor = { id = 9 }
input = {}
ok = { id = 9 }

[[example]]
name = "the usual caller"
anonymous = false
input = {}
ok = { id = 1 }
"#;
    let at = dir.join("scripts/who/am_i/spec.toml");
    fs::write(&at, spec).unwrap();
    fs::write(
        dir.join("scripts/who/am_i/body.rs"),
        "pub fn run(cx: &mut Cx, _input: Input) -> Result<Output, Error> {\n    Ok(Output { id: cx.actor.id })\n}\n",
    )
    .unwrap();
    for args in [&["test"][..], &["test", "--quick"][..]] {
        let (ok, out, err) = kumi(&dir, args);
        assert!(ok, "{args:?}:\n{out}\n{err}");
    }
    let (ok, out, err) = kumi(&dir, &["engines", "--json"]);
    assert!(ok && out.contains("\"different\":[]"), "{out}\n{err}");

    fs::write(&at, spec.replace("[examples]\n", "[examples]\nactor = { id = 2 }\n")).unwrap();
    let (ok, out, err) = kumi(&dir, &["check"]);
    assert!(!ok && format!("{out}{err}").contains("say two different things about the caller"), "{out}\n{err}");

    let _ = fs::remove_dir_all(&dir);
}
