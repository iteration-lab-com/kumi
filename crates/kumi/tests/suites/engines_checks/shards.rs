//! One shard's problem does not stop the others: scripts of the shards that have none are
//! still checked and tested, the run fails all the same, and it says which shard was skipped
//! and why. A problem with the app as a whole (kumi.toml, schema.sql, the seed file) stops
//! everything, as does a command that needs every shard.
//!
//!   cargo test -p kumi --test shards -- --nocapture
use crate::pgkit;
use pgkit::*;
use std::path::{Path, PathBuf};

const ADD: &str = r#"kind = "action"
route = "POST /notes"
actor = "user"

[input]
body = { type = "text", max = 100 }

[output]
id = "int"

[effects]
write = ["notes"]

[query.insert]
sql = "INSERT INTO notes (owner_id, body) VALUES (:owner_id, :body)"
args = { owner_id = "int", body = "text" }
returns = "id"

[[example]]
name = "adds a note"
input = { body = "hello" }
ok = { id = 1 }
"#;
const ADD_BODY: &str =
    "pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {\n    let id = cx.db.insert(cx.actor.id, &input.body)?;\n    Ok(Output { id })\n}\n";

const PURGE: &str = r#"kind = "action"
route = "POST /admin/purge"
actor = "role:admin"

[input]
owner_id = { type = "int", min = 1 }

[output]
gone = "int"

[errors]
EXTRA_ERROR

[effects]
write = ["notes"]

[query.purge]
sql = "DELETE FROM notes WHERE owner_id = :owner_id"
args = { owner_id = "int" }
returns = "exec"

[[example]]
name = "purges"
input = { owner_id = 3 }
ok = { gone = 0 }
"#;
const PURGE_BODY: &str = "pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {\n    Ok(Output { gone: cx.db.purge(input.owner_id)? as i64 })\n}\n";

const LIST: &str = r#"kind = "page"
route = "GET /admin/notes"
actor = "role:admin"

[input]

[output]
n = "int"

[effects]
read = ["notes"]

[query.n]
sql = "SELECT COUNT(*) FROM notes"
returns = "scalar:int"
allow_scan = true

[[example]]
name = "counts"
input = {}
ok = { n = 0 }
"#;

/// Two shards: `notes` (one script) and `admin` (two). `purge_errors` goes under `[errors]`
/// of admin/purge: a declared error with no example is E021.
fn app(name: &str, purge_errors: &str) -> PathBuf {
    let dir = tmp(name);
    write(&dir, "kumi.toml", "name = \"notes\"\n");
    write(
        &dir,
        "schema.sql",
        "CREATE TABLE notes (id INTEGER PRIMARY KEY, owner_id INTEGER NOT NULL, body TEXT NOT NULL);\nCREATE INDEX notes_owner ON notes (owner_id);\n",
    );
    script(&dir, "notes/add", ADD, ADD_BODY);
    script(&dir, "admin/purge", &PURGE.replace("EXTRA_ERROR", purge_errors), PURGE_BODY);
    script(&dir, "admin/list", LIST, "pub fn run(cx: &mut Cx, _input: Input) -> Result<Output, Error> {\n    Ok(Output { n: cx.db.n()? })\n}\n");
    write(&dir, "scripts/admin/list/view.html", "<p>{{ n }} notes</p>\n");
    dir
}

fn replace(dir: &Path, file: &str, from: &str, to: &str) {
    let p = dir.join(file);
    let text = std::fs::read_to_string(&p).unwrap();
    assert!(text.contains(from), "{file} does not contain {from:?}");
    std::fs::write(p, text.replace(from, to)).unwrap();
}

/// The run failed, skipped `admin` saying why, and went on with `notes`.
fn skipped_admin(out: &str, ok: bool, verb: &str) {
    assert!(!ok, "a run that skipped a shard must fail:\n{out}");
    assert!(out.contains("kumi: shard `admin` was skipped: 1 problem in it (above)") && out.contains("The other shards were."), "{out}");
    assert!(out.contains(&format!("kumi {verb}: failed · 1 shard skipped (admin) · 1 scripts in 1 shards")), "{out}");
    assert!(!out.contains(&format!("kumi {verb}: ok")), "{out}");
}

#[test]
fn a_spec_error_in_one_shard_leaves_the_others_checked_and_tested() {
    let dir = app("spec", "gone_already = 409");
    let e021 = "error[E021] scripts/admin/purge/spec.toml: error `gone_already` has no example";
    // The whole app: `notes` is compiled and its two tests run.
    let (ok, out) = kumi(&dir, &["test", "--fresh"]);
    assert!(out.contains(e021), "{out}");
    skipped_admin(&out, ok, "test");
    assert!(out.contains("2 tests passed (1 shards run, 0 unchanged)"), "{out}");
    // One script and one shard of the others: the same, and its tests ran.
    for filter in ["notes/add", "notes"] {
        let (ok, out) = kumi(&dir, &["test", "--fresh", filter]);
        skipped_admin(&out, ok, "test");
        assert!(out.contains(e021) && out.contains("2 tests passed (1 shards run, 0 unchanged)"), "{filter}: {out}");
    }
    // The shard with the error, or a script in it (even one that is itself fine): nothing to run.
    for filter in ["admin", "admin/purge", "admin/list"] {
        let (ok, out) = kumi(&dir, &["test", filter]);
        assert!(
            !ok && out.contains(e021) && out.contains(&format!("nothing was run: `{filter}` is in shard `admin`")) && !out.contains("tests passed"),
            "{filter}: {out}"
        );
    }
    // `check` compiles the other shard and fails too.
    let (ok, out) = kumi(&dir, &["check", "--fresh"]);
    skipped_admin(&out, ok, "check");
    assert!(out.contains("(1 units compiled, 0 cached)"), "{out}");
    // What the body of a script in a sound shard can use is still shown; not for the other shard.
    let (ok, out) = kumi(&dir, &["show", "notes/add"]);
    assert!(ok && out.contains("cx.db.insert(owner_id: i64, body: &str)") && !out.contains("E021"), "{out}");
    let (ok, out) = kumi(&dir, &["show", "admin/list"]);
    assert!(!ok && out.contains(e021), "{out}");
    // A binary and the route list need every shard.
    for cmd in ["build", "routes"] {
        let (ok, out) = kumi(&dir, &[cmd]);
        assert!(!ok && out.contains(e021) && out.contains("kumi: 1 problem found") && !out.contains("POST"), "{cmd}: {out}");
    }
    assert!(!dir.join(".kumi/dev/notes").exists());
    // With the error gone everything runs and the run passes.
    replace(&dir, "scripts/admin/purge/spec.toml", "gone_already = 409", "");
    let (ok, out) = kumi(&dir, &["test"]);
    assert!(ok && out.contains("kumi test: ok · 3 scripts in 2 shards") && out.contains("6 tests passed"), "{out}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn sql_template_and_unreadable_spec_errors_stay_in_their_shard_too() {
    // A query that does not prepare (the SQL check).
    let dir = app("sql", "");
    replace(&dir, "scripts/admin/purge/spec.toml", "DELETE FROM notes WHERE owner_id", "DELETE FROM notes WHERE owner");
    let (ok, out) = kumi(&dir, &["test", "--fresh"]);
    skipped_admin(&out, ok, "test");
    assert!(out.contains("error[E101] scripts/admin/purge/spec.toml") && out.contains("2 tests passed"), "{out}");
    // A template that names a field the page does not have (found when the shard's code is generated).
    let dir2 = app("tmpl", "");
    write(&dir2, "scripts/admin/list/view.html", "<p>{{ count }} notes</p>\n");
    let (ok, out) = kumi(&dir2, &["test", "--fresh"]);
    skipped_admin(&out, ok, "test");
    assert!(out.contains("error[E020] scripts/admin/list/view.html") && out.contains("2 tests passed"), "{out}");
    let (ok, out) = kumi(&dir2, &["test", "admin/list"]);
    assert!(!ok && out.contains("nothing was run: `admin/list` is in shard `admin`"), "{out}");
    // A spec that cannot be read at all.
    let dir3 = app("toml", "");
    write(&dir3, "scripts/admin/purge/spec.toml", "kind = \n");
    let (ok, out) = kumi(&dir3, &["check", "--fresh"]);
    skipped_admin(&out, ok, "check");
    assert!(out.contains("error[E001] scripts/admin/purge/spec.toml"), "{out}");
    // A body that does not compile is the compiler's to report: the other shard's tests still run.
    let dir4 = app("rustc", "");
    replace(&dir4, "scripts/admin/purge/body.rs", "as i64", "as i32");
    let (ok, out) = kumi(&dir4, &["test", "--fresh", "notes"]);
    assert!(ok && out.contains("2 tests passed"), "{out}");
    for d in [dir, dir2, dir3, dir4] {
        let _ = std::fs::remove_dir_all(d);
    }
}

#[test]
fn a_script_that_queues_a_job_with_a_broken_spec_is_told_so() {
    let dir = app("job", "");
    script(
        &dir,
        "mail/notify",
        "kind = \"jobb\"\n",
        "pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {\n    let _ = (cx, input);\n    Ok(Output {})\n}\n",
    );
    replace(&dir, "scripts/notes/add/spec.toml", "write = [\"notes\"]", "write = [\"notes\"]\njobs = [\"mail/notify\"]");
    let (ok, out) = kumi(&dir, &["test", "--fresh"]);
    // `notes` cannot be built without knowing what the job takes; `admin` depends on neither.
    assert!(!ok && out.contains("error[E003] scripts/mail/notify/spec.toml: unknown kind `jobb`"), "{out}");
    assert!(
        out.contains("error[E014] scripts/notes/add/spec.toml: effects.jobs lists `mail/notify`, whose own spec.toml has an error")
            && out.contains("fix: fix scripts/mail/notify/spec.toml first"),
        "{out}"
    );
    assert!(out.contains("failed · 2 shards skipped (mail, notes) · 2 scripts in 1 shards") && out.contains("4 tests passed (1 shards run"), "{out}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_problem_with_the_whole_app_stops_everything() {
    // An invariant in kumi.toml that is not a query.
    let dir = app("wide", "");
    write(&dir, "kumi.toml", "name = \"notes\"\n\n[[invariant]]\nname = \"nonsense\"\nsql = \"SELECT COUNT(*) FROM nowhere\"\nis = 0\n");
    let (ok, out) = kumi(&dir, &["test", "--fresh"]);
    assert!(
        !ok && out.contains("error[E110] kumi.toml") && out.contains("kumi: 1 problem found") && !out.contains("tests passed") && !out.contains("skipped"),
        "{out}"
    );
    let (ok, out) = kumi(&dir, &["test", "notes/add"]);
    assert!(!ok && out.contains("error[E110] kumi.toml") && !out.contains("tests passed"), "{out}");
    // A schema that does not load, with a spec error in one shard besides: both are listed, nothing runs.
    write(&dir, "kumi.toml", "name = \"notes\"\n");
    replace(&dir, "scripts/admin/purge/spec.toml", "[errors]\n", "[errors]\ngone_already = 409\n");
    replace(&dir, "schema.sql", "CREATE INDEX", "CREATE INDX");
    let (ok, out) = kumi(&dir, &["check"]);
    assert!(
        !ok && out.contains("error[E108] schema.sql") && out.contains("error[E021]") && out.contains("kumi: 2 problems found") && !out.contains("skipped"),
        "{out}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}
