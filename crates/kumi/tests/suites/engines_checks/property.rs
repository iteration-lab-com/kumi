//! The generated property test, end to end: it starts every sequence of calls from the seed
//! file's rows, names ids the seed holds, and says what it takes to see a failure again.
//!
//!   cargo test -p kumi --test property -- --nocapture
use crate::pgkit;
use pgkit::*;
use std::path::{Path, PathBuf};

/// A help desk in two tables. An agent holds tickets; the invariant says only agents do.
pub const SCHEMA: &str = "CREATE TABLE users (id INTEGER PRIMARY KEY, name TEXT NOT NULL, role TEXT NOT NULL);
CREATE TABLE tickets (id INTEGER PRIMARY KEY, subject TEXT NOT NULL, assignee_id INTEGER REFERENCES users (id));
CREATE INDEX tickets_assignee ON tickets (assignee_id);
";
pub const SEED: &str = "INSERT INTO users (id, name, role) VALUES (1, 'Root', 'admin'), (2, 'Agnes', 'agent'), (3, 'Carl', 'customer'), (4, 'Dora', 'customer'), (5, 'Abel', 'agent');
INSERT INTO tickets (id, subject, assignee_id) VALUES (1, 'Printer', NULL), (2, 'Login', 2), (3, 'Invoice', 2);
";
pub const TOML: &str = "name = \"helpdesk\"\nseed = \"seed.sql\"\n\n[[invariant]]\nname = \"an assigned ticket's assignee is an agent\"\nsql = \"SELECT COUNT(*) FROM tickets JOIN users ON users.id = tickets.assignee_id WHERE users.role != 'agent'\"\nis = 0\n";

const SET_ROLE: &str = r#"kind = "action"
route = "POST /users/:id/role"
actor = "role:admin"

[input]
id = { type = "int", min = 1 }
role = { type = "text", one_of = ["customer", "agent", "admin"] }

[output]
id = "int"

[errors]
not_found = 404

[effects]
write = ["users", "tickets"]

[query.user]
sql = "SELECT id, role FROM users WHERE id = :id"
args = { id = "int" }
returns = "one?"

[query.set_role]
sql = "UPDATE users SET role = :role WHERE id = :id"
args = { role = "text", id = "int" }
returns = "exec"

[query.unassign]
sql = "UPDATE tickets SET assignee_id = NULL WHERE assignee_id = :id"
args = { id = "int" }
returns = "exec"

[[example]]
name = "demotes an agent and frees their tickets"
seed = "INSERT INTO users (id, name, role) VALUES (1, 'Root', 'admin'), (2, 'Agnes', 'agent'); INSERT INTO tickets (id, subject, assignee_id) VALUES (1, 'Login', 2)"
input = { id = 2, role = "customer" }
ok = { id = 2 }
db = [{ sql = "SELECT COUNT(*) FROM tickets WHERE assignee_id IS NULL", is = 1 }]

[[example]]
name = "refuses a user that does not exist"
input = { id = 9, role = "agent" }
err = "not_found"
"#;

/// Right: whoever stops being an agent loses their tickets.
const RIGHT: &str = "pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {\n    let Some(user) = cx.db.user(input.id)? else { return Err(Error::NotFound) };\n    cx.db.set_role(&input.role, user.id)?;\n    if input.role != \"agent\" {\n        cx.db.unassign(user.id)?;\n    }\n    Ok(Output { id: user.id })\n}\n";
/// The planted bug: only a new customer loses them, so an agent made admin keeps tickets.
/// It shows only on a user who still holds tickets, which in the seed is user 2.
const PLANTED: &str = "pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {\n    let Some(user) = cx.db.user(input.id)? else { return Err(Error::NotFound) };\n    cx.db.set_role(&input.role, user.id)?;\n    if input.role == \"customer\" {\n        cx.db.unassign(user.id)?;\n    }\n    Ok(Output { id: user.id })\n}\n";

fn helpdesk(name: &str, body: &str) -> PathBuf {
    let dir = tmp(name);
    write(&dir, "kumi.toml", TOML);
    write(&dir, "schema.sql", SCHEMA);
    write(&dir, "seed.sql", SEED);
    script(&dir, "admin/set_role", SET_ROLE, body);
    dir
}

fn done(dir: &Path) {
    let _ = std::fs::remove_dir_all(dir);
}

/// The lines of a failed run that say what failed: without the timing line.
fn report(out: &str) -> String {
    out.lines().filter(|l| !l.starts_with("test result:") && !l.starts_with("kumi test:")).collect::<Vec<_>>().join("\n")
}

#[test]
fn a_bug_that_shows_only_on_an_untouched_seed_row_is_caught() {
    let dir = helpdesk("untouched", RIGHT);
    let (ok, out) = kumi(&dir, &["test"]);
    assert!(ok && out.contains("3 tests passed"), "{out}");
    // With one long sequence on one database, an early call changed user 2 before the call
    // that exposes the bug came, on every run alike, and this passed.
    write(&dir, "scripts/admin/set_role/body.rs", PLANTED);
    let (ok, out) = kumi(&dir, &["test"]);
    assert!(!ok, "the planted bug was not caught:\n{out}");
    // Which test, which sequence, which call; the invariant with both numbers; the input and the caller.
    assert!(
        out.contains("scripts/admin/set_role/spec.toml, property test, sequence 12 of 24, call 1: invariant broken: an assigned ticket's assignee is an agent"),
        "{out}"
    );
    assert!(out.contains("expected 0, got 2"), "{out}");
    assert!(out.contains("starting from a database holding the rows of seed.sql:\n      1. Input { id: 2, role: \"admin\" } as Some(Actor { id: "), "{out}");
    // The same on every run, so the failure can be seen again.
    let (again_ok, again) = kumi(&dir, &["test"]);
    assert!(!again_ok);
    assert_eq!(report(&out), report(&again));
    // Only the property test found it: the two examples still pass.
    assert!(out.contains("2 passed; 1 failed"), "{out}");
    done(&dir);
}

const BUMP: &str = r#"kind = "action"
route = "POST /bump"
actor = "public"

[input]

[output]
n = "int"

[effects]
write = ["counter"]

[query.bump]
sql = "UPDATE counter SET n = n + 1 WHERE id = 1"
returns = "exec"

[query.n]
sql = "SELECT n FROM counter WHERE id = 1"
returns = "scalar:int"

[[example]]
name = "counts"
seed = "INSERT INTO counter (id, n) VALUES (1, 0)"
input = {}
ok = { n = 1 }
"#;

#[test]
fn every_sequence_starts_from_the_seed_and_a_failure_lists_its_calls() {
    let dir = tmp("fresh");
    let toml = |most: u32| {
        format!(
            "name = \"counts\"\nseed = \"rows/start.sql\"\n\n[[invariant]]\nname = \"few calls\"\nsql = \"SELECT COUNT(*) FROM counter WHERE n > {most}\"\nis = 0\n"
        )
    };
    // The longest sequence makes six calls. All 64 calls on one database would count to 64.
    write(&dir, "kumi.toml", &toml(6));
    write(&dir, "schema.sql", "CREATE TABLE counter (id INTEGER PRIMARY KEY, n INTEGER NOT NULL);\n");
    write(&dir, "rows/start.sql", "INSERT INTO counter (id, n) VALUES (1, 0);\n");
    script(
        &dir,
        "count/bump",
        BUMP,
        "pub fn run(cx: &mut Cx, _input: Input) -> Result<Output, Error> {\n    cx.db.bump()?;\n    Ok(Output { n: cx.db.n()? })\n}\n",
    );
    let (ok, out) = kumi(&dir, &["test"]);
    assert!(ok, "{out}");
    // One less, and the first six-call sequence breaks it at its last call. All six are listed.
    write(&dir, "kumi.toml", &toml(5));
    let (ok, out) = kumi(&dir, &["test"]);
    assert!(!ok && out.contains("scripts/count/bump/spec.toml, property test, sequence 6 of 24, call 6: invariant broken: few calls"), "{out}");
    assert!(out.contains("the rows of rows/start.sql:\n      1. Input as ") && out.contains("\n      6. Input as "), "{out}");
    assert!(!out.contains("  7. "), "{out}");
    // Rows of the seed that break an invariant by themselves are the seed's fault, said once, with its name.
    write(&dir, "rows/start.sql", "INSERT INTO counter (id, n) VALUES (1, 9);\n");
    let (ok, out) = kumi(&dir, &["test", "property"]);
    assert!(!ok && out.contains("rows/start.sql, before any call (the seed's own rows): invariant broken: few calls"), "{out}");
    // An app without a seed file starts every sequence empty, and says so.
    write(&dir, "kumi.toml", "name = \"counts\"\n\n[[invariant]]\nname = \"one counter\"\nsql = \"SELECT COUNT(*) FROM counter\"\nis = 1\n");
    let (ok, out) = kumi(&dir, &["test", "property"]);
    assert!(!ok && out.contains("an empty database, before any call: invariant broken: one counter"), "{out}");
    done(&dir);
}

#[test]
fn a_script_that_panics_is_shown_with_the_call_that_did_it() {
    let dir = helpdesk("panics", RIGHT);
    // An index that only some ids are in range of.
    write(
        &dir,
        "scripts/admin/set_role/body.rs",
        "pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {\n    let Some(user) = cx.db.user(input.id)? else { return Err(Error::NotFound) };\n    let names = vec![\"a\", \"b\"];\n    let _ = names[(user.id as usize) - 1];\n    Ok(Output { id: user.id })\n}\n",
    );
    let (ok, out) = kumi(&dir, &["test", "property"]);
    assert!(!ok && out.contains("index out of bounds"), "{out}");
    // The panic comes from inside the call; the test still says which call it was.
    assert!(out.contains("scripts/admin/set_role/spec.toml, property test, sequence 2 of 24, call 2: the script panicked"), "{out}");
    assert!(out.contains("\n    2. Input { id: 3, role: "), "{out}");
    done(&dir);
}

/// A script two roles may call, which writes down who called.
const NOTE: &str = r#"kind = "action"
route = "POST /tickets/:id/note"
actor = ["role:agent", "role:admin"]

[input]
id = { type = "int", min = 1 }

[output]
by = "text"

[effects]
write = ["users"]

[query.mark]
sql = "UPDATE users SET name = :role WHERE id = :id"
args = { role = "text", id = "int" }
returns = "exec"

[[example]]
name = "an agent may"
input = { id = 1 }
ok = { by = "agent" }
"#;

#[test]
fn a_script_for_several_roles_is_called_as_each_of_them() {
    let dir = tmp("eachrole");
    let toml = |role: &str| {
        format!(
            "name = \"helpdesk\"\nseed = \"seed.sql\"\n\n[[invariant]]\nname = \"never marked by {role}\"\nsql = \"SELECT COUNT(*) FROM users WHERE name = '{role}'\"\nis = 0\n"
        )
    };
    write(&dir, "schema.sql", SCHEMA);
    write(&dir, "seed.sql", SEED);
    script(
        &dir,
        "tickets/note",
        NOTE,
        "pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {\n    cx.db.mark(&cx.actor.role, input.id)?;\n    Ok(Output { by: cx.actor.role.clone() })\n}\n",
    );
    // Each role's call breaks "never marked by <that role>": so each role is tried, and on a seeded user.
    for role in ["agent", "admin"] {
        write(&dir, "kumi.toml", &toml(role));
        let (ok, out) = kumi(&dir, &["test", "property"]);
        assert!(!ok && out.contains(&format!("invariant broken: never marked by {role}")), "{role}: {out}");
        assert!(out.contains(&format!("role: \"{role}\"")), "{role}: {out}");
    }
    // And no other role is ever used.
    write(&dir, "kumi.toml", &toml("user"));
    let (ok, out) = kumi(&dir, &["test"]);
    assert!(ok, "{out}");
    done(&dir);
}
