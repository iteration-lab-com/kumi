//! What a failed test says: every failure names the spec file, and a value the database
//! returned that is not what the spec declares names the query and the column.
//! Also who an example calls a script as when it gives only part of an actor.
//!
//!   cargo test -p kumi --test reports -- --nocapture
use crate::pgkit;
use pgkit::*;
use std::path::{Path, PathBuf};

const SCHEMA: &str = "CREATE TABLE payments (id INTEGER PRIMARY KEY, invoice_id INTEGER NOT NULL, amount INTEGER NOT NULL);\nCREATE INDEX payments_invoice ON payments (invoice_id);\nCREATE TABLE seen (id INTEGER PRIMARY KEY, actor_id INTEGER NOT NULL, role TEXT NOT NULL);\n";

/// A page that sums an invoice's payments, as an agent would first write it.
const PAID: &str = r#"kind = "page"
route = "GET /invoices/:id/paid"
actor = "ACTOR"

[input]
id = { type = "int", min = 1 }

[output]
paid = "int"
last = "row:last"

[effects]
read = ["payments"]

[query.paid_sum]
sql = "SELECT SUM(amount) FROM payments WHERE invoice_id = :id"
args = { id = "int" }
returns = "scalar:int"

[query.last]
sql = "SELECT MAX(id) AS id, COUNT(*) AS n FROM payments WHERE invoice_id = :id"
args = { id = "int" }
returns = "one"
cols = { id = "int", n = "int" }

[[example]]
name = "an invoice with payments"
seed = "INSERT INTO payments (invoice_id, amount) VALUES (1, 300), (1, 200)"
input = { id = 1 }
ok = { paid = 500 }
"#;
const PAID_BODY: &str = "pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {\n    let paid = cx.db.paid_sum(input.id)?;\n    Ok(Output { paid, last: cx.db.last(input.id)? })\n}\n";

fn app(name: &str, actor: &str) -> PathBuf {
    let dir = tmp(name);
    write(&dir, "kumi.toml", "name = \"pay\"\n");
    write(&dir, "schema.sql", SCHEMA);
    script(&dir, "invoices/paid", &PAID.replace("ACTOR", actor), PAID_BODY);
    write(&dir, "scripts/invoices/paid/view.html", "<p>{{ paid }} in {{ last.n }}</p>\n");
    dir
}

fn replace(dir: &Path, file: &str, from: &str, to: &str) {
    let p = dir.join(file);
    let text = std::fs::read_to_string(&p).unwrap();
    assert!(text.contains(from), "{file} does not contain {from:?}");
    std::fs::write(p, text.replace(from, to)).unwrap();
}

const SPEC: &str = "scripts/invoices/paid/spec.toml";

#[test]
fn a_value_that_is_not_what_the_spec_declares_names_the_query() {
    let dir = app("null", "user");
    // SUM over no rows is NULL, and the scalar is declared `int`.
    replace(&dir, SPEC, "\n[[example]]", "\n[[example]]\nname = \"an invoice nobody paid\"\ninput = { id = 2 }\nok = { paid = 0 }\n\n[[example]]");
    let (ok, out) = kumi(&dir, &["test", "nobody"]);
    assert!(!ok && out.contains("scripts/invoices/paid/spec.toml, example `an invoice nobody paid`"), "{out}");
    assert!(out.contains("query `paid_sum`: expected int, got Null") && out.contains("COALESCE(SUM(x), 0)") && out.contains("scalar:int?"), "{out}");
    // The property test meets the same failure and names the query too.
    let (ok, out) = kumi(&dir, &["test", "property"]);
    assert!(
        !ok && out.contains(
            "property test, sequence 1 of 24, call 1: the script hit a database error it should have prevented: query `paid_sum`: expected int, got Null"
        ),
        "{out}"
    );
    // With the sum made safe, the next query is the one: a column of a row, by its name.
    replace(&dir, SPEC, "SELECT SUM(amount) FROM", "SELECT COALESCE(SUM(amount), 0) FROM");
    let (ok, out) = kumi(&dir, &["test", "nobody"]);
    assert!(!ok && out.contains("query `last`, column `id`: expected int, got Null") && out.contains("declare it nullable under cols"), "{out}");
    replace(&dir, SPEC, "cols = { id = \"int\", n = \"int\" }", "cols = { id = \"int?\", n = \"int\" }");
    let (ok, out) = kumi(&dir, &["test"]);
    assert!(ok && out.contains("3 tests passed"), "{out}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn an_invariant_an_examples_seed_breaks_names_the_spec_file_and_the_seed() {
    let dir = app("invariant", "user");
    replace(&dir, SPEC, "SELECT SUM(amount) FROM", "SELECT COALESCE(SUM(amount), 0) FROM");
    replace(&dir, SPEC, "cols = { id = \"int\", n = \"int\" }", "cols = { id = \"int?\", n = \"int\" }");
    write(
        &dir,
        "kumi.toml",
        "name = \"pay\"\n\n[[invariant]]\nname = \"no payment above 250\"\nsql = \"SELECT COUNT(*) FROM payments WHERE amount > 250\"\nis = 0\n",
    );
    let (ok, out) = kumi(&dir, &["test"]);
    assert!(!ok, "{out}");
    // The page only reads: it is the example's own seed that breaks the invariant, and the
    // failure says so, with the row.
    assert!(
        out.contains("scripts/invoices/paid/spec.toml, example `an invoice with payments`: the example's seed breaks an invariant before the script runs: no payment above 250\n    SELECT COUNT(*) FROM payments WHERE amount > 250\n    expected 0, got 1\n    the rows it counts:\n      id = 1, invoice_id = 1, amount = 300"),
        "{out}"
    );
    // An example's own seed that does not load names the spec and the example, not only the SQL error.
    replace(&dir, SPEC, "VALUES (1, 300), (1, 200)", "VALUES (1, 200), (NULL, 20)");
    let (ok, out) = kumi(&dir, &["test", "example"]);
    assert!(
        !ok && out.contains("scripts/invoices/paid/spec.toml, example `an invoice with payments`: its seed does not load into the schema:")
            && out.contains("payments.invoice_id"),
        "{out}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// An action that writes down who called it.
const WHO: &str = r#"kind = "action"
route = "POST /seen"
actor = ACTOR

[input]

[output]
id = "int"
role = "text"

[effects]
write = ["seen"]

[query.note]
sql = "INSERT INTO seen (actor_id, role) VALUES (:id, :role)"
args = { id = "int", role = "text" }
returns = "exec"

[[example]]
name = "called with no actor given"
input = {}
ok = { id = 1, role = "FIRST" }

[[example]]
name = "called with only an id"
actor = { id = 4 }
input = {}
ok = { id = 4, role = "FIRST" }
db = [{ sql = "SELECT role FROM seen WHERE actor_id = 4", is = "FIRST" }]

[[example]]
name = "called with only a role"
actor = { role = "OTHER" }
input = {}
EXPECT

[[example]]
name = "called with both"
actor = { id = 9, role = "FIRST" }
input = {}
ok = { id = 9, role = "FIRST" }
"#;
const WHO_BODY: &str = "pub fn run(cx: &mut Cx, _input: Input) -> Result<Output, Error> {\n    cx.db.note(cx.actor.id, &cx.actor.role)?;\n    Ok(Output { id: cx.actor.id, role: cx.actor.role.clone() })\n}\n";

fn who(name: &str, actor: &str, first: &str, other: &str, expect: &str) -> PathBuf {
    let dir = tmp(name);
    write(&dir, "kumi.toml", "name = \"pay\"\n");
    write(&dir, "schema.sql", SCHEMA);
    script(&dir, "seen/note", &WHO.replace("ACTOR", actor).replace("FIRST", first).replace("OTHER", other).replace("EXPECT", expect), WHO_BODY);
    dir
}

#[test]
fn an_example_actor_keeps_the_default_of_each_field_it_leaves_out() {
    // One required role: an example that gives only an id is still called with that role.
    let dir = who("role", "\"role:customer\"", "customer", "agent", "err = \"forbidden\"");
    let (ok, out) = kumi(&dir, &["test"]);
    assert!(ok && out.contains("5 tests passed"), "{out}");
    // A failure for the wrong caller says who the example called as.
    replace(&dir, "scripts/seen/note/spec.toml", "err = \"forbidden\"", "ok = {}");
    let (ok, out) = kumi(&dir, &["test", "example"]);
    assert!(!ok && out.contains("example `called with only a role`: the example expects success, but the script returned error `forbidden`: Forbidden (called as actor id 1 with role `agent`)"), "{out}");
    let _ = std::fs::remove_dir_all(&dir);
    // Anyone signed in: the default role is `user`, as before.
    let dir = who("user", "\"user\"", "user", "admin", "ok = { id = 1, role = \"admin\" }");
    let (ok, out) = kumi(&dir, &["test"]);
    assert!(ok && out.contains("5 tests passed"), "{out}");
    let _ = std::fs::remove_dir_all(&dir);
    // Several roles: the first is the default, and each of them is let in.
    let dir = who("roles", "[\"role:agent\", \"role:admin\"]", "agent", "admin", "ok = { id = 1, role = \"admin\" }");
    let (ok, out) = kumi(&dir, &["test"]);
    assert!(ok && out.contains("5 tests passed"), "{out}");
    // Any other role is refused, and nobody signed in is unauthorized.
    replace(
        &dir,
        "scripts/seen/note/spec.toml",
        "actor = { role = \"admin\" }\ninput = {}\nok = { id = 1, role = \"admin\" }",
        "actor = { role = \"customer\" }\ninput = {}\nerr = \"forbidden\"\n\n[[example]]\nname = \"nobody\"\nanonymous = true\ninput = {}\nerr = \"unauthorized\"",
    );
    let (ok, out) = kumi(&dir, &["test"]);
    assert!(ok && out.contains("6 tests passed"), "{out}");
    // `routes`, `show` and the routing table (what the dashboard's script list prints) name both.
    let (ok, out) = kumi(&dir, &["routes"]);
    assert!(ok && out.contains("seen/note  role:agent|admin"), "{out}");
    let (ok, out) = kumi(&dir, &["show", "seen/note"]);
    assert!(ok && out.contains("POST /seen · actor: role:agent|admin") && out.contains("cx.actor: Actor"), "{out}");
    let (ok, out) = kumi(&dir, &["check"]);
    assert!(ok, "{out}");
    let main = std::fs::read_to_string(dir.join(".kumi/gen/main.rs")).unwrap();
    assert!(main.contains("actor: \"role:agent|admin\""), "{main}");
    let _ = std::fs::remove_dir_all(&dir);
}
