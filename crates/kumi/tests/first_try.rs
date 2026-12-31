//! What the obvious first try runs into, held to one round: every miss of a page in one report,
//! a failure printed once, values of another type that reach the parser as they are written,
//! no warning about a parameter every script has, and the newest rows without `allow_scan`.
//!
//!   cargo test -p kumi --test first_try -- --nocapture
mod pgkit;
mod tmpkit;
use pgkit::*;
use std::path::{Path, PathBuf};

const SCHEMA: &str = "CREATE TABLE customers (id INTEGER PRIMARY KEY, name TEXT NOT NULL);
CREATE TABLE notes (id INTEGER PRIMARY KEY, customer_id INTEGER NOT NULL REFERENCES customers (id), body TEXT NOT NULL, stars INTEGER NOT NULL DEFAULT 0);
";
const PG_SCHEMA: &str = "CREATE TABLE customers (id BIGINT PRIMARY KEY, name TEXT NOT NULL);
CREATE TABLE notes (id BIGINT PRIMARY KEY, customer_id BIGINT NOT NULL REFERENCES customers (id), body TEXT NOT NULL, stars BIGINT NOT NULL DEFAULT 0);
";
const LIST: &str = r#"kind = "page"
route = "GET /notes"
actor = "user"
title = "Notes"

[input]
before = { type = "int", min = 1, optional = true }

[output]
notes = "rows:notes"

[effects]
read = ["notes", "customers"]

[query.notes]
sql = "SELECT n.id, n.body, c.name FROM notes n JOIN customers c ON c.id = n.customer_id ORDER BY n.id DESC LIMIT :limit"
args = { limit = "int" }
returns = "many"

[[example]]
name = "newest first"
seed = "INSERT INTO customers (id, name) VALUES (1, 'Tom & Co'); INSERT INTO notes (id, customer_id, body) VALUES (1, 1, 'Due 2026-10-21'), (2, 1, 'Second')"
ok = { notes = 2 }
html_contains = ["<h1>Notes</h1>", "Tom &amp; Co"]
"#;
const LIST_BODY: &str = "pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {\n    Ok(Output { notes: cx.db.notes(20)? })\n}\n";
const LIST_VIEW: &str = "<h1>Notes</h1>\n{% for n in notes %}<p>{{ n.body }} by <b>{{ n.name }}</b></p>\n{% end %}";
const PICK: &str = r#"kind = "action"
route = "POST /notes/pick"
actor = "user"

[input]
ids = { type = "list:int", min_items = 1, max_items = 10, min = 1 }
weight = { type = "float", optional = true }
extra = { type = "json", optional = true }
stars = { type = "int", optional = true }

[output]
picked = "int"
weight = "float?"
extra = "json?"

[[example]]
name = "repeated items are kept"
input = { ids = [2, 2], weight = 1.5, extra = { price = 2.5 } }
ok = { picked = 2, weight = 1.5, extra = '{"price":2.5}' }
"#;
const PICK_BODY: &str = "pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {\n    Ok(Output { picked: input.ids.len() as i64, weight: input.weight, extra: input.extra })\n}\n";
const L: &str = "scripts/notes/list/spec.toml";
const P: &str = "scripts/notes/pick/spec.toml";

fn app(name: &str) -> PathBuf {
    let dir = tmp(&format!("first-try-{name}"));
    write(&dir, "kumi.toml", "name = \"firsttry\"\n");
    write(&dir, "schema.sql", SCHEMA);
    script(&dir, "notes/list", LIST, LIST_BODY);
    write(&dir, "scripts/notes/list/view.html", LIST_VIEW);
    script(&dir, "notes/pick", PICK, PICK_BODY);
    dir
}

fn change(dir: &Path, file: &str, from: &str, to: &str) {
    let p = dir.join(file);
    let text = std::fs::read_to_string(&p).unwrap();
    assert!(text.contains(from), "{file} does not contain {from:?}");
    std::fs::write(p, text.replace(from, to)).unwrap();
}

fn append(dir: &Path, file: &str, text: &str) {
    let p = dir.join(file);
    let old = std::fs::read_to_string(&p).unwrap();
    std::fs::write(p, format!("{old}{text}")).unwrap();
}

#[test]
fn values_of_another_type_reach_the_parser_as_the_example_writes_them() {
    let dir = app("values");
    for (name, input) in [
        ("a fraction", "ids = [1.5]"),
        ("a text in the list", "ids = [\"no\"]"),
        ("no list", "ids = \"no\""),
        ("one number", "ids = 3"),
        ("a fraction for a whole number", "ids = [1], stars = 1.5"),
        ("not finite", "ids = [1], stars = inf"),
    ] {
        append(&dir, P, &format!("\n[[example]]\nname = \"{name}\"\ninput = {{ {input} }}\nerr = \"invalid\"\n"));
    }
    append(&dir, L, "\n[[example]]\nname = \"a fractional cursor\"\ninput = { before = 1.5 }\nerr = \"invalid\"\n");
    // Neither engine takes one of them for a value that was left out; and a fraction inside a
    // JSON value stays a number (it is in the first example of `pick`).
    let (ok, out) = kumi(&dir, &["test"]);
    assert!(ok && !out.contains("E901") && !out.contains("not run by"), "{out}");
    // A parameter every script has is no warning, used or not.
    assert!(!out.contains("warning"), "{out}");
    let (ok, out) = kumi(&dir, &["test", "--quick", "--fresh"]);
    assert!(ok && !out.contains("not run by"), "{out}");
    // Where another type is not what the example is about, it is still refused, and told how.
    append(&dir, P, "\n[[example]]\nname = \"by mistake\"\ninput = { ids = 3 }\nok = { picked = 1 }\n");
    let (ok, out) = kumi(&dir, &["check"]);
    assert!(
        !ok && out.contains("input `ids` must be a list of int") && out.contains("ids = [1, 2]; or, to show what") && out.contains("err = \"invalid\""),
        "{out}"
    );
}

#[test]
fn an_unused_variable_of_the_script_is_still_a_warning() {
    let dir = app("warnings");
    // A name of this run's own: the compiler speaks once, and a kept result says nothing.
    let spare = format!("spare_{}", std::process::id());
    change(&dir, "scripts/notes/list/body.rs", "    Ok(", &format!("    let {spare} = 1;\n    Ok("));
    let (ok, out) = kumi(&dir, &["check"]);
    assert!(ok && out.contains(&format!("unused variable: `{spare}`")) && out.contains("warning: 1 warning emitted"), "{out}");
    assert!(!out.contains("unused variable: `input`"), "{out}");
}

#[test]
fn a_page_that_misses_several_texts_says_so_once_and_all_at_once() {
    let dir = app("misses");
    change(
        &dir,
        L,
        "html_contains = [",
        "html_lacks = [\"Second\"]\nhtml_contains = [\"<h1>notes</h1>\", \"Tom & Co\", \"Second by Tom\", \"Due 2026-10-22\", \"Ann\", ",
    );
    let (ok, quick) = kumi(&dir, &["test", "--quick"]);
    let (failed, out) = kumi(&dir, &["test"]);
    for said in [
        "example `newest first`: the page does not contain \"<h1>notes</h1>\", but it has \"<h1>Notes</h1>\"",
        "the page does not contain \"Tom & Co\", but it has \"Tom &amp; Co\"",
        "the page does not contain \"Second by Tom\", but it has \"Second by <b>Tom\"",
        "the page does not contain \"Due 2026-10-22\" (closest: \"Due 2026-10-21 by \")",
        "the page does not contain \"Ann\"\n",
        "the page contains \"Second\", which the example says it must not:\n",
    ] {
        assert!(!ok && quick.contains(said), "{said}\n{quick}");
        assert!(!failed && out.contains(said), "{said}\n{out}");
    }
    // The page once, though both engines looked at it; what failed is in the last lines as well.
    for text in [&quick, &out] {
        assert_eq!(text.matches("<p>Due 2026-10-21 by <b>Tom &amp; Co</b></p>").count(), 1, "{text}");
    }
    assert!(!out.contains("E901") && !out.contains(" stdout ----") && out.contains("tests failed in shard `notes`:"), "{out}");
    let last: Vec<&str> = out.trim_end().lines().rev().take(3).collect();
    assert!(last[0] == "kumi: failed" && last[1].contains("list::tests::example_1_newest_first: ") && last[2].starts_with("in short (1 failed"), "{out}");
}

/// The complete guide is searched more than it is read (`kumi docs guide | rg html_contains`):
/// what comes back is the sentences that match, and all of it still says what the file says.
#[test]
fn a_search_in_the_guide_finds_sentences_not_pages() {
    let (ok, printed) = kumi(Path::new("."), &["docs", "guide"]);
    let file = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../../AGENTS.md")).unwrap();
    let words = |text: &str| text.split_whitespace().map(str::to_string).collect::<Vec<_>>();
    assert!(ok && words(&printed) == words(&file));
    assert!(printed.len() < file.len() + file.len() / 50, "{} bytes, the file has {}", printed.len(), file.len());
    for word in ["html_contains", "allow_scan", "property", "role"] {
        let found = |text: &str| text.lines().filter(|l| l.contains(word)).map(str::len).sum::<usize>();
        assert!(found(&printed) * 10 < found(&file) * 7, "{word}: {} bytes, {} in the file", found(&printed), found(&file));
    }
}

/// A word that is a topic and no heading: `guide` in front of it does not mean all of the guide.
#[test]
fn a_topic_asked_of_the_guide_is_the_topic() {
    let docs = |args: &[&str]| kumi(Path::new("."), args);
    let (ok, topic) = docs(&["docs", "roles"]);
    assert!(ok && docs(&["docs", "guide", "roles"]) == (true, topic.clone()));
    let (ok, both) = docs(&["docs", "guide", "roles", "examples"]);
    assert!(ok && both.starts_with(&topic) && both.contains("## examples: ") && both.len() < 10_000, "{} bytes", both.len());
    // A heading, or part of one, is still that section; what is neither is told the headings.
    let (ok, section) = docs(&["docs", "guide", "callers", "are", "told"]);
    assert!(ok && section.starts_with("### How callers are told apart\n"), "{section}");
    let (ok, none) = docs(&["docs", "guide", "nothing", "like", "it"]);
    assert!(!ok && none.contains("the guide has no section `nothing like it`") && none.contains("Changing the schema"), "{none}");
}

/// Queries that read on past what they return, each as SQL and whether a LIMIT ends it.
const READS: &[(&str, bool)] = &[
    ("SELECT id, body FROM notes ORDER BY id DESC LIMIT 5", true),
    ("SELECT n.id, c.name FROM notes n LEFT JOIN customers c ON c.id = n.customer_id ORDER BY n.id LIMIT 5", true),
    ("SELECT id, body FROM notes ORDER BY id DESC", false),
    ("SELECT id, body FROM notes WHERE stars = 3 ORDER BY id DESC LIMIT 5", false),
    ("SELECT id, body FROM notes ORDER BY body LIMIT 5", false),
    ("SELECT DISTINCT body FROM notes LIMIT 5", false),
    ("SELECT n.id, m.body FROM notes n JOIN notes m ON m.customer_id = n.id ORDER BY n.id DESC LIMIT 5", false),
    ("SELECT id, body FROM notes ORDER BY id DESC LIMIT 5 OFFSET 900", false),
    ("SELECT SUM(stars) AS id FROM notes LIMIT 1", false),
];

fn newest_rows(dir: &Path, run: impl Fn(&Path, &[&str]) -> (bool, String)) {
    let (ok, out) = run(dir, &["check"]);
    assert!(ok, "the newest rows of everyone, by primary key, read no more than they return:\n{out}");
    for (sql, ends) in READS {
        let from = "\n[[example]]\nname = \"newest first\"";
        let query = format!("\n[query.more]\nsql = \"{sql}\"\nreturns = \"many\"\n{}", if sql.contains("SUM") { "cols = { id = \"int?\" }\n" } else { "" });
        change(dir, L, from, &format!("{query}{from}"));
        let (ok, out) = run(dir, &["check"]);
        assert_eq!((ok, out.contains("error[E106]")), (*ends, !ends), "{sql}\n{out}");
        change(dir, L, &query, "");
    }
}

#[test]
fn the_newest_rows_need_no_allow_scan_and_a_limit_alone_excuses_nothing() {
    newest_rows(&app("newest"), kumi);
}

#[test]
fn the_newest_rows_need_no_allow_scan_on_postgres_either() {
    let Some(pg) = Pg::start("first-try") else { return };
    let dir = app("newest-pg");
    write(&dir, "kumi.toml", "name = \"firsttry\"\ndatabase = \"postgres\"\n");
    write(&dir, "schema.sql", PG_SCHEMA);
    newest_rows(&dir, |dir, args| pg.kumi(dir, args));
}

/// One query that serves two kinds of caller by a switch: what is said names the way out, not
/// the ORDER BY and LIMIT the query already has.
#[test]
fn a_query_with_a_switch_is_told_to_be_two_queries() {
    switches(&app("switch"), "id", kumi);
}

#[test]
fn a_query_with_a_switch_is_told_to_be_two_queries_on_postgres_too() {
    let Some(pg) = Pg::start("first-try-switch") else { return };
    let dir = app("switch-pg");
    write(&dir, "kumi.toml", "name = \"firsttry\"\ndatabase = \"postgres\"\n");
    write(&dir, "schema.sql", PG_SCHEMA);
    switches(&dir, "notes.id", |dir, args| pg.kumi(dir, args));
}

/// `other`: what the database does not take for a column of the result.
fn switches(dir: &Path, other: &str, run: impl Fn(&Path, &[&str]) -> (bool, String)) {
    let from = "\n[[example]]\nname = \"newest first\"";
    let add = |sql: &str| format!("\n[query.more]\nsql = \"{sql}\"\nargs = {{ mine = \"int\", all = \"bool\", limit = \"int\" }}\nreturns = \"many\"\n");
    let two = "write one query for each and choose in body.rs: ";
    let own = "SELECT notes.id, customers.name FROM notes JOIN customers ON customers.id = notes.customer_id WHERE NOT :all AND notes.customer_id = :mine";
    let every = "SELECT notes.id, customers.name FROM notes JOIN customers ON customers.id = notes.customer_id WHERE :all";
    for (sql, code, said) in [
        ("SELECT id FROM notes WHERE customer_id = :mine OR :all ORDER BY id DESC LIMIT :limit".to_string(), "error[E106]", two),
        (format!("{own} UNION ALL {every} ORDER BY 1 DESC LIMIT :limit"), "error[E106]", two),
        (
            format!("{own} UNION ALL {every} ORDER BY {other} DESC LIMIT :limit"),
            "error[E101]",
            "after a UNION, ORDER BY takes a column of the result: its number (`ORDER BY 1 DESC`)",
        ),
    ] {
        let query = add(&sql);
        change(dir, L, from, &format!("{query}{from}"));
        let (ok, out) = run(dir, &["check"]);
        assert!(!ok && out.contains(code) && out.contains(said), "{sql}\n{out}");
        change(dir, L, &query, "");
    }
}

#[test]
fn a_scalar_of_several_columns_is_told_which_returns_fits() {
    let dir = app("scalar");
    append(&dir, L, "\n[query.one]\nsql = \"SELECT id, body FROM notes WHERE id = :id\"\nargs = { id = \"int\" }\nreturns = \"scalar:int?\"\n");
    let (ok, out) = kumi(&dir, &["check"]);
    assert!(!ok && out.contains("error[E107]") && out.contains("write returns = \"one?\" (\"many\" for a list of them)"), "{out}");
}

#[test]
fn a_path_into_the_standard_library_is_told_the_name_that_is_in_scope() {
    let dir = app("std-paths");
    let body = |line: &str| {
        format!(
            "pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {{\n    let mut notes = cx.db.notes(20)?;\n    {line}\n    Ok(Output {{ notes }})\n}}\n"
        )
    };
    for (line, said) in [
        (
            "notes.sort_by_key(|n| std::cmp::Reverse(n.id));",
            "`std::cmp::Reverse` is not allowed in a script body\n  fix: write `Reverse`: it is in scope as it is",
        ),
        (
            "notes.sort_by(|a, b| std::cmp::Ordering::Equal);",
            "`std::cmp::Ordering::Equal` is not allowed in a script body\n  fix: write `Ordering::Equal`: it is in scope as it is",
        ),
        ("notes.truncate(std::cmp::min(3, notes.len()));", "`std::cmp::min` is not allowed in a script body\n  fix: write it as a method: `a.min(b)`"),
        ("std::fs::read(\"x\");", "`std` is not allowed in a script body\n  fix: a script reaches the outside world only through `cx`"),
    ] {
        write(&dir, "scripts/notes/list/body.rs", &body(line));
        let (ok, out) = kumi(&dir, &["check"]);
        assert!(!ok && out.contains(said), "{line}\n{out}");
    }
    // And the name it is told works, in both engines.
    write(&dir, "scripts/notes/list/body.rs", &body("notes.sort_by_key(|n| (Reverse(n.name.clone()), n.id));"));
    let (ok, out) = kumi(&dir, &["test"]);
    assert!(ok && !out.contains("E901") && !out.contains("not run by"), "{out}");
}

#[test]
fn a_renamed_table_keeps_its_rows() {
    let dir = app("rename");
    write(&dir, "schema.sql", &format!("{SCHEMA}CREATE INDEX notes_stars ON notes (stars);\n"));
    let (ok, out) = kumi(&dir, &["migrate", "new", "init"]);
    assert!(ok, "{out}");
    let renamed = SCHEMA.replace("CREATE TABLE notes", "CREATE TABLE memos");
    write(&dir, "schema.sql", &format!("{renamed}CREATE INDEX memos_stars ON memos (stars);\n"));
    let spec = LIST.replace("FROM notes n", "FROM memos n").replace("INTO notes", "INTO memos").replace("read = [\"notes\"", "read = [\"memos\"");
    write(&dir, L, &spec);
    let (ok, out) = kumi(&dir, &["test"]);
    assert!(!ok && out.contains("`ALTER TABLE notes RENAME TO memos;` in a new migration keeps its rows"), "{out}");
    let (ok, out) = kumi(&dir, &["migrate", "new", "rename_notes"]);
    assert!(ok && out.contains("with it the migrations give schema.sql"), "{out}");
    let text = std::fs::read_to_string(dir.join("migrations/0002_rename_notes.sql")).unwrap();
    let statements: Vec<&str> = text.lines().filter(|l| !l.starts_with("--") && !l.is_empty()).collect();
    assert_eq!(statements, ["ALTER TABLE notes RENAME TO memos;", "DROP INDEX notes_stars;", "CREATE INDEX memos_stars ON memos (stars);"], "{text}");
    let (ok, out) = kumi(&dir, &["test"]);
    assert!(ok, "{out}");
    // Two tables it could be, or other columns: nothing is guessed, and nothing is dropped.
    write(
        &dir,
        "schema.sql",
        &format!("{renamed}CREATE INDEX memos_stars ON memos (stars);\n")
            .replace("memos", "texts")
            .replace("CREATE TABLE customers", "CREATE TABLE people")
            .replace("REFERENCES customers", "REFERENCES people")
            .replace("name TEXT NOT NULL)", "name TEXT NOT NULL, email TEXT)"),
    );
    let (_, out) = kumi(&dir, &["migrate", "new", "more"]);
    let text = std::fs::read_to_string(dir.join("migrations/0003_more.sql")).unwrap();
    assert!(
        text.contains("\nALTER TABLE memos RENAME TO texts;\n") && text.contains("\nCREATE TABLE people (") && !text.contains("\nDROP TABLE"),
        "{text}\n{out}"
    );
}
