//! What someone who writes a script the obvious way is told, or allowed: an example that gives
//! an input as another type to show the refusal (leaving one out is in `examples_more.rs`), a seed that breaks an invariant by itself, the built-in `unauthorized` and
//! `forbidden` in every script, and diagnostics that end in what to write.
//!
//!   cargo test -p kumi --test ergonomics -- --nocapture
use crate::pgkit;
use pgkit::*;
use std::path::{Path, PathBuf};

const SCHEMA: &str = "CREATE TABLE users (id INTEGER PRIMARY KEY, name TEXT NOT NULL);
CREATE TABLE invoices (id INTEGER PRIMARY KEY, owner_id INTEGER NOT NULL REFERENCES users (id), status TEXT NOT NULL DEFAULT 'draft', total INTEGER NOT NULL DEFAULT 0);
CREATE INDEX invoices_owner ON invoices (owner_id);
CREATE TABLE lines (id INTEGER PRIMARY KEY, invoice_id INTEGER NOT NULL REFERENCES invoices (id), amount INTEGER NOT NULL);
CREATE INDEX lines_invoice ON lines (invoice_id);
";

const APP: &str = r#"name = "ergo"

[[invariant]]
name = "an invoice total equals the sum of its lines"
sql = "SELECT COUNT(*) FROM invoices WHERE total != (SELECT COALESCE(SUM(amount), 0) FROM lines WHERE lines.invoice_id = invoices.id)"
is = 0
"#;

/// Add a line to one of the caller's invoices.
const ADD: &str = r#"kind = "action"
route = "POST /invoices/:id/lines"
actor = "user"

[input]
id = { type = "int", min = 1 }
amount = { type = "int", min = 1, max = 1000000 }
note = { type = "text", max = 100, optional = true }
urgent = "bool"

[output]
total = "int"

[errors]
not_found = 404

[effects]
write = ["invoices", "lines"]

[query.invoice]
sql = "SELECT id, total FROM invoices WHERE id = :id AND owner_id = :owner_id"
args = { id = "int", owner_id = "int" }
returns = "one?"

[query.add]
sql = "INSERT INTO lines (invoice_id, amount) VALUES (:id, :amount)"
args = { id = "int", amount = "int" }
returns = "exec"

[query.raise]
sql = "UPDATE invoices SET total = total + :amount WHERE id = :id"
args = { id = "int", amount = "int" }
returns = "exec"

[[example]]
name = "adds a line"
seed = "INSERT INTO users (id, name) VALUES (1, 'Ada'); INSERT INTO invoices (id, owner_id) VALUES (1, 1)"
input = { id = 1, amount = 300, urgent = false }
ok = { total = 300 }

[[example]]
name = "an invoice that is not there"
input = { id = 9, amount = 300, urgent = false }
err = "not_found"
"#;
const ADD_BODY: &str = "pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {\n    let Some(invoice) = cx.db.invoice(input.id, cx.actor.id)? else { return Err(Error::NotFound) };\n    cx.db.add(invoice.id, input.amount)?;\n    cx.db.raise(invoice.id, input.amount)?;\n    Ok(Output { total: invoice.total + input.amount })\n}\n";
const SPEC: &str = "scripts/invoices/add_line/spec.toml";

fn app(name: &str) -> PathBuf {
    let dir = tmp(&format!("ergo-{name}"));
    write(&dir, "kumi.toml", APP);
    write(&dir, "schema.sql", SCHEMA);
    script(&dir, "invoices/add_line", ADD, ADD_BODY);
    dir
}

fn append(dir: &Path, file: &str, text: &str) {
    let p = dir.join(file);
    let old = std::fs::read_to_string(&p).unwrap();
    std::fs::write(p, format!("{old}{text}")).unwrap();
}

fn replace(dir: &Path, file: &str, from: &str, to: &str) {
    let p = dir.join(file);
    let text = std::fs::read_to_string(&p).unwrap();
    assert!(text.contains(from), "{file} does not contain {from:?}");
    std::fs::write(p, text.replace(from, to)).unwrap();
}

#[test]
fn an_example_that_expects_invalid_may_show_a_refused_input() {
    let dir = app("refused");
    // Left out, another type, and a value that only breaks a rule: all three are `invalid`.
    append(
        &dir,
        SPEC,
        "\n[[example]]\nname = \"an amount is required\"\ninput = { id = 1 }\nerr = \"invalid\"\n\n[[example]]\nname = \"an amount is a number\"\ninput = { id = 1, amount = \"lots\", urgent = true }\nerr = \"invalid\"\n\n[[example]]\nname = \"an id is a number\"\ninput = { id = \"abc\", amount = 5 }\nerr = \"invalid\"\n\n[[example]]\nname = \"an amount is at least 1\"\ninput = { id = 1, amount = 0, urgent = false }\nerr = \"invalid\"\n",
    );
    let (ok, out) = kumi(&dir, &["test", "--fresh"]);
    assert!(ok && out.contains("7 tests passed"), "{out}");
    let (_, shown) = kumi(&dir, &["test", "an_amount_is_required"]);
    assert!(shown.contains("1 tests passed") || shown.contains("1 test passed"), "{shown}");

    // Only an example that expects the refusal may do so; the others are told how.
    let dir = app("refused-not");
    append(
        &dir,
        SPEC,
        "\n[[example]]\nname = \"no amount\"\ninput = { id = 1 }\nok = {}\n\n[[example]]\nname = \"text amount\"\ninput = { id = 1, amount = \"x\", urgent = true }\nerr = \"not_found\"\n",
    );
    let (ok, out) = kumi(&dir, &["check"]);
    assert!(!ok && out.contains("error[E013] scripts/invoices/add_line/spec.toml: example `no amount`: required input `amount` is missing"), "{out}");
    assert!(out.contains("example `text amount`: input `amount` must be int"), "{out}");
    assert!(out.contains("to show what a caller who sends another type is told, expect err = \"invalid\""), "{out}");

    // An example that says `invalid` where the framework lets the input through still fails,
    // as a test: a missing bool reads as false, so this call succeeds.
    let dir = app("refused-bool");
    append(
        &dir,
        SPEC,
        "\n[[example]]\nname = \"urgent left out\"\nseed = \"INSERT INTO users (id, name) VALUES (1, 'Ada'); INSERT INTO invoices (id, owner_id) VALUES (1, 1)\"\ninput = { id = 1, amount = 5 }\nerr = \"invalid\"\n",
    );
    let (ok, out) = kumi(&dir, &["test", "urgent"]);
    assert!(!ok && out.contains("example `urgent left out`") && out.contains("the example expects error `invalid`, but the script succeeded"), "{out}");
}

#[test]
fn an_examples_seed_that_breaks_an_invariant_is_reported_as_the_seeds() {
    let dir = app("seed");
    append(
        &dir,
        SPEC,
        "\n[[example]]\nname = \"a second line\"\nseed = \"INSERT INTO users (id, name) VALUES (1, 'Ada'); INSERT INTO invoices (id, owner_id, total) VALUES (1, 1, 500); INSERT INTO lines (invoice_id, amount) VALUES (1, 200)\"\ninput = { id = 1, amount = 300, urgent = false }\nok = { total = 800 }\n",
    );
    let (ok, out) = kumi(&dir, &["test", "second"]);
    assert!(!ok, "{out}");
    assert!(
        out.contains("scripts/invoices/add_line/spec.toml, example `a second line`: the example's seed breaks an invariant before the script runs: an invoice total equals the sum of its lines"),
        "{out}"
    );
    // The rows the invariant counts, by column, and what to do.
    assert!(out.contains("the rows it counts:") && out.contains("id = 1, owner_id = 1, status = 'draft', total = 500"), "{out}");
    assert!(out.contains("fix: the script has not been called yet"), "{out}");
    assert!(!out.contains("`a second line`: invariant broken"), "{out}");
    // The last lines of a failed run say what failed, for output that is cut to its end.
    let last: Vec<&str> = out.trim_end().lines().rev().take(3).collect();
    assert!(
        last[0] == "kumi: failed" && last[1].starts_with("  add_line::tests::example_3_a_second_line: scripts/invoices/add_line/spec.toml, example `a second line`: the example's seed breaks an invariant") && last[2].starts_with("in short (1 failed"),
        "{out}"
    );

    // With rows that add up, the same example passes; and a script that breaks the invariant
    // itself is still said to have done so, now with the rows.
    replace(&dir, SPEC, "VALUES (1, 1, 500)", "VALUES (1, 1, 200)");
    replace(&dir, SPEC, "ok = { total = 800 }", "ok = { total = 500 }");
    let (ok, out) = kumi(&dir, &["test", "second"]);
    assert!(ok, "{out}");
    replace(&dir, "scripts/invoices/add_line/body.rs", "    cx.db.raise(invoice.id, input.amount)?;\n", "    cx.db.raise(invoice.id, input.amount + 1)?;\n");
    let (ok, out) = kumi(&dir, &["test", "second"]);
    assert!(
        !ok && out.contains("example `a second line`: invariant broken: an invoice total equals the sum of its lines") && out.contains("total = 501"),
        "{out}"
    );
}

/// A public script that tells callers apart itself, as an agent writes it.
const WHO: &str = r#"kind = "action"
route = "POST /whoami"
actor = "public"

[output]
id = "int"

[errors]
ERRORS

[[example]]
name = "nobody is turned away"
err = "unauthorized"

[[example]]
name = "a guest may not"
actor = { id = 2, role = "guest" }
err = "forbidden"

[[example]]
name = "a user may"
actor = { id = 2, role = "user" }
ok = { id = 2 }
"#;
const WHO_BODY: &str = "pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {\n    let _ = input;\n    let Some(actor) = &cx.actor else { return Err(Error::Unauthorized) };\n    if actor.role != \"user\" {\n        return Err(Error::Forbidden);\n    }\n    Ok(Output { id: actor.id })\n}\n";

#[test]
fn every_script_with_a_route_has_unauthorized_and_forbidden() {
    let dir = app("builtin");
    script(&dir, "session/whoami", &WHO.replace("[errors]\nERRORS\n\n", ""), WHO_BODY);
    let (ok, out) = kumi(&dir, &["test", "session"]);
    assert!(ok && out.contains("4 tests passed"), "{out}");
    let (ok, shown) = kumi(&dir, &["show", "session/whoami"]);
    assert!(ok && shown.contains("Unauthorized") && shown.contains("Forbidden"), "{shown}");
    // Over HTTP the two are the framework's answers: 401 and 403 with its codes.
    let bin = build_plain(&dir);
    let db = dir.join("who.db");
    let mut server = Server::spawn(&bin, db.to_str().unwrap(), "ergo-who", &[("KUMI_SECRET", "0123456789abcdef0123456789abcdef")]);
    server.wait_listening().unwrap();
    let (status, _, body) = request(&server.addr, "POST", "/whoami", &[("content-type", "application/json")], "{}");
    server.kill();
    assert!(status == 401 && body.contains("\"error\":\"unauthorized\""), "{status} {body}");
}

#[test]
fn a_declared_401_or_403_is_refused_with_the_built_in_named() {
    // The name an agent made up for "not signed in": every client would be told another code.
    let dir = app("status-401");
    script(&dir, "session/whoami", &WHO.replace("ERRORS", "not_signed_in = 401"), WHO_BODY);
    let (ok, out) = kumi(&dir, &["check"]);
    assert!(
        !ok && out.contains("error[E025] scripts/session/whoami/spec.toml: error `not_signed_in` has status 401, which is the built-in error `unauthorized`"),
        "{out}"
    );
    assert!(out.contains("return `Err(Error::Unauthorized)` from body.rs") && out.contains("err = \"unauthorized\""), "{out}");

    let dir = app("status-403");
    script(&dir, "session/whoami", &WHO.replace("ERRORS", "not_yours = { status = 403, message = \"No.\" }"), WHO_BODY);
    let (ok, out) = kumi(&dir, &["check"]);
    assert!(!ok && out.contains("error[E025]") && out.contains("error `not_yours` has status 403, which is the built-in error `forbidden`"), "{out}");
    assert!(out.contains("return `Err(Error::Forbidden)` from body.rs"), "{out}");

    // `forbidden` itself may still be declared, to give it a sentence of its own.
    let dir = app("status-own");
    script(&dir, "session/whoami", &WHO.replace("ERRORS", "forbidden = { status = 403, message = \"Ask an admin.\" }"), WHO_BODY);
    let (ok, out) = kumi(&dir, &["test", "session"]);
    assert!(ok, "{out}");
}

#[test]
fn a_table_scan_names_the_index_that_stops_it() {
    // A lookup by a column that has no index: the index is named, and adding it is the fix.
    let dir = app("scan");
    append(
        &dir,
        SPEC,
        "\n[query.mine]\nsql = \"SELECT i.id FROM invoices i WHERE i.owner_id = :owner_id AND i.status = :status ORDER BY i.id\"\nargs = { owner_id = \"int\", status = \"text\" }\nreturns = \"many\"\n",
    );
    replace(&dir, "schema.sql", "CREATE INDEX invoices_owner ON invoices (owner_id);\n", "");
    let (ok, out) = kumi(&dir, &["check"]);
    assert!(!ok && out.contains("error[E106] scripts/invoices/add_line/spec.toml: [query.mine]: reads every row of `invoices`"), "{out}");
    // The index it names was tried against the planner, so writing it down is the whole fix.
    let index = "CREATE INDEX invoices_owner_id_status ON invoices (owner_id, status);";
    assert!(out.contains(&format!("fix: add to schema.sql: {index}")) && out.contains("set allow_scan = true under [query.mine]"), "{out}");
    append(&dir, "schema.sql", &format!("{index}\n"));
    let (ok, out) = kumi(&dir, &["check"]);
    assert!(ok, "{out}");
}

#[test]
fn a_scan_no_index_would_stop_says_so() {
    let dir = app("scan-all");
    append(&dir, SPEC, "\n[query.everything]\nsql = \"SELECT id, total FROM invoices ORDER BY id DESC\"\nreturns = \"many\"\n");
    let (ok, out) = kumi(&dir, &["check"]);
    assert!(!ok && out.contains("[query.everything]: reads every row of `invoices`"), "{out}");
    assert!(out.contains("no WHERE or JOIN condition on a column of `invoices`") && out.contains("set allow_scan = true under [query.everything]"), "{out}");
    assert!(!out.contains("add to schema.sql"), "{out}");
}

#[test]
fn a_pattern_search_is_not_told_to_add_an_index_that_would_not_be_used() {
    // The server runs a statement with the plan it has before a value is bound, so `LIKE :pattern`
    // never uses an index. The fix line must be judged the same way: no index is named.
    let dir = app("scan-like");
    append(
        &dir,
        SPEC,
        "\n[query.named]\nsql = \"SELECT id FROM invoices WHERE status LIKE :pattern ORDER BY id\"\nargs = { pattern = \"text\" }\nreturns = \"many\"\n",
    );
    let (ok, out) = kumi(&dir, &["check"]);
    assert!(!ok && out.contains("[query.named]: reads every row of `invoices`"), "{out}");
    assert!(!out.contains("add to schema.sql"), "an index was named for a pattern search: {out}");
    assert!(out.contains("set allow_scan = true under [query.named]"), "{out}");
}

#[test]
fn a_seed_that_lacks_a_new_column_is_told_which() {
    let dir = app("seed-column");
    append(&dir, "kumi.toml", "");
    replace(&dir, "kumi.toml", "name = \"ergo\"\n", "name = \"ergo\"\nseed = \"seed.sql\"\n");
    write(&dir, "seed.sql", "INSERT INTO users (id, name) VALUES (1, 'Ada');\nINSERT INTO invoices (id, owner_id) VALUES (1, 1);\n");
    let (ok, out) = kumi(&dir, &["check"]);
    assert!(ok, "{out}");
    // A column is added the way a task asks for it: NOT NULL, no default.
    replace(&dir, "schema.sql", "total INTEGER NOT NULL DEFAULT 0);", "total INTEGER NOT NULL DEFAULT 0, due_ms INTEGER NOT NULL);");
    let (ok, out) = kumi(&dir, &["check"]);
    assert!(!ok && out.contains("error[E111] seed.sql"), "{out}");
    assert!(
        out.contains("`invoices.due_ms` is NOT NULL in schema.sql and this statement gives it no value") && out.contains("NOT NULL DEFAULT <value>"),
        "{out}"
    );
    // An INSERT without a column list no longer matches the table.
    write(&dir, "seed.sql", "INSERT INTO users (id, name) VALUES (1, 'Ada');\nINSERT INTO invoices VALUES (1, 1, 'draft', 0);\n");
    let (ok, out) = kumi(&dir, &["check"]);
    assert!(!ok && out.contains("error[E111] seed.sql") && out.contains("name its columns"), "{out}");
}

#[test]
fn spec_and_sql_errors_end_in_what_to_write() {
    // E021: the example to add, with this script's own inputs.
    let dir = app("fix-e021");
    replace(&dir, SPEC, "not_found = 404\n", "not_found = 404\nclosed = 409\n");
    let (ok, out) = kumi(&dir, &["check"]);
    assert!(!ok && out.contains("error[E021]") && out.contains("error `closed` has no example"), "{out}");
    assert!(out.contains("input = { id = 1, amount = 1, urgent = false }, err = \"closed\""), "{out}");

    // E001: a spec that is not TOML.
    let dir = app("fix-e001");
    replace(&dir, SPEC, "[output]\ntotal = \"int\"\n", "[output]\ntotal = \"int\"\ntotal = \"int\"\n");
    let (ok, out) = kumi(&dir, &["check"]);
    assert!(
        !ok && out.contains("error[E001] scripts/invoices/add_line/spec.toml: not valid TOML") && out.contains("fix: a key or a table is written twice"),
        "{out}"
    );

    // E101: SQL of another database.
    let dir = app("fix-e101");
    replace(&dir, SPEC, "WHERE id = :id AND owner_id = :owner_id", "WHERE id = :id::int AND owner_id = :owner_id");
    let (ok, out) = kumi(&dir, &["check"]);
    assert!(!ok && out.contains("error[E101]") && out.contains("fix: the statement does not parse as SQLite"), "{out}");
}
