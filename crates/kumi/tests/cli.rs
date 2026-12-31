//! End-to-end tests of the `kumi` binary: the example app passes, and each kind of mistake
//! is reported with its code. The first run builds the runtime, which takes a while.
use crate::tmpkit;
use std::path::{Path, PathBuf};
use std::process::Command;

fn kumi(dir: &Path, args: &[&str]) -> (bool, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_kumi")).args(args).arg("--dir").arg(dir).output().expect("run kumi");
    (out.status.success(), format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr)))
}

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").canonicalize().unwrap()
}

/// A one-script app in a fresh folder. `edit` may change the files before the check.
fn app(name: &str, edit: impl FnOnce(&Path)) -> PathBuf {
    let dir = tmpkit::own(std::env::temp_dir().join(format!("kumi-test-{}-{name}", std::process::id())));
    let _ = std::fs::remove_dir_all(&dir);
    let s = dir.join("scripts/notes/add");
    std::fs::create_dir_all(&s).unwrap();
    std::fs::write(dir.join("kumi.toml"), "name = \"notes\"\n").unwrap();
    std::fs::write(
        dir.join("schema.sql"),
        "CREATE TABLE notes (id INTEGER PRIMARY KEY, owner_id INTEGER NOT NULL, body TEXT NOT NULL);\nCREATE TABLE tags (id INTEGER PRIMARY KEY, name TEXT NOT NULL);\n",
    )
    .unwrap();
    std::fs::write(
        s.join("spec.toml"),
        r#"kind = "action"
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
db = [{ sql = "SELECT COUNT(*) FROM notes WHERE owner_id = 1", is = 1 }]
"#,
    )
    .unwrap();
    std::fs::write(
        s.join("body.rs"),
        "pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {\n    let id = cx.db.insert(cx.actor.id, &input.body)?;\n    Ok(Output { id })\n}\n",
    )
    .unwrap();
    edit(&dir);
    dir
}

fn replace(dir: &Path, file: &str, from: &str, to: &str) {
    let p = dir.join(file);
    let text = std::fs::read_to_string(&p).unwrap();
    assert!(text.contains(from), "{file} does not contain {from:?}");
    std::fs::write(p, text.replace(from, to)).unwrap();
}

const SPEC: &str = "scripts/notes/add/spec.toml";
const BODY: &str = "scripts/notes/add/body.rs";

fn expect(name: &str, code: &str, needle: &str, edit: impl FnOnce(&Path)) {
    let dir = app(name, edit);
    let (ok, out) = kumi(&dir, &["check"]);
    let _ = std::fs::remove_dir_all(&dir);
    assert!(!ok, "{name}: expected a failure, got:\n{out}");
    assert!(out.contains(code), "{name}: expected {code}, got:\n{out}");
    assert!(out.contains(needle), "{name}: expected the message to mention {needle:?}, got:\n{out}");
}

#[test]
fn the_base_app_passes_and_caches() {
    let dir = app("base", |_| {});
    let (ok, out) = kumi(&dir, &["test"]);
    assert!(ok, "{out}");
    let (ok, out) = kumi(&dir, &["test"]);
    assert!(ok && out.contains("0 shards run, 1 unchanged"), "second run should reuse the result:\n{out}");
    let (ok, out) = kumi(&dir, &["show", "notes/add"]);
    assert!(ok && out.contains("cx.db.insert(owner_id: i64, body: &str) -> Result<i64, DbError>"), "{out}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn spec_mistakes_are_reported() {
    expect("e002", "E002", "did you mean `route`", |d| replace(d, SPEC, "route =", "rout ="));
    expect("e005", "E005", "no maximum length", |d| replace(d, SPEC, "{ type = \"text\", max = 100 }", "\"text\""));
    expect("e010", "E010", "`unwrap` is not allowed", |d| replace(d, BODY, "&input.body)?;", "&input.body).unwrap();"));
    expect("e010b", "E010", "`std` is not allowed", |d| {
        replace(d, BODY, "Ok(Output { id })", "let _ = std::fs::read(\"/etc/passwd\");\n    Ok(Output { id })")
    });
    expect("e010glob", "E010", "only named helper imports", |d| replace(d, BODY, "pub fn run", "use helpers::math::*;\npub fn run"));
    expect("e012", "E012", "no examples", |d| {
        let p = d.join(SPEC);
        let t = std::fs::read_to_string(&p).unwrap();
        std::fs::write(p, t.split("[[example]]").next().unwrap()).unwrap();
    });
    expect("e013", "E013", "which the spec does not declare", |d| replace(d, SPEC, "ok = { id = 1 }", "err = \"nope\""));
    expect("e015", "E015", "an action must not use GET", |d| replace(d, SPEC, "POST /notes", "GET /notes"));
}

#[test]
fn file_input_mistakes_are_reported() {
    const TEXT: &str = "body = { type = \"text\", max = 100 }";
    let with = |field: &'static str| move |d: &Path| replace(d, SPEC, TEXT, &format!("{TEXT}\n{field}"));
    expect("e060", "E060", "`doc` is a file with no `max_bytes`", with("doc = { type = \"file\", optional = true }"));
    expect("e060b", "E060", "max_bytes = 0 is not a size", with("doc = { type = \"file\", max_bytes = 0, optional = true }"));
    expect("e060c", "E060", "max_bytes and accept only apply to a file", |d| replace(d, SPEC, TEXT, "body = { type = \"text\", max = 100, max_bytes = 5 }"));
    expect("e060d", "E060", "min, max, one_of and trim do not apply to a file", with("doc = { type = \"file\", max_bytes = 9, max = 5, optional = true }"));
    expect(
        "e061",
        "E061",
        "`image/*` in `accept` is not a content type",
        with("doc = { type = \"file\", max_bytes = 9, accept = [\"image/*\"], optional = true }"),
    );
    expect("e030f", "E030", "list input `docs` has no maximum number of items", with("docs = { type = \"list:file\", max_bytes = 9 }"));
    // A file is given to an action: not to a page, and a page keeps none.
    let page_with_files = |d: &Path| {
        let page = d.join("scripts/notes/pic");
        std::fs::create_dir_all(&page).unwrap();
        let spec = "kind = \"page\"\nroute = \"GET /pic\"\nactor = \"user\"\ntitle = \"Pic\"\n\n[input]\npic = { type = \"file\", max_bytes = 9, optional = true }\n\n[output]\nn = \"int\"\n\n[effects]\nfiles = true\n\n[[example]]\nname = \"shows\"\ninput = {}\nok = { n = 1 }\n";
        std::fs::write(page.join("spec.toml"), spec).unwrap();
        std::fs::write(page.join("body.rs"), "pub fn run(_cx: &mut Cx, _input: Input) -> Result<Output, Error> {\n    Ok(Output { n: 1 })\n}\n").unwrap();
        std::fs::write(page.join("view.html"), "<main>{{ n }}</main>\n").unwrap();
    };
    expect("e062", "E062", "a page takes no file: only an action does", page_with_files);
    expect("e062page", "E062", "file_url(id) in body.rs or {{ id | file_url }} in view.html", page_with_files);
    // An example's file that is not there, and one that is no file.
    let given = |file: &'static str| {
        move |d: &Path| {
            replace(d, SPEC, TEXT, &format!("{TEXT}\ndoc = {{ type = \"file\", max_bytes = 9, optional = true }}"));
            replace(d, SPEC, "input = { body = \"hello\" }", &format!("input = {{ body = \"hello\", doc = {file} }}"));
        }
    };
    expect("e063", "E063", "the file given as `doc` cannot be used: fixtures/nope.png cannot be read", given("{ file = \"fixtures/nope.png\" }"));
    expect("e063b", "E063", "`../../etc/passwd` is not a path inside the app folder", given("{ file = \"../../etc/passwd\" }"));
    expect("e063c", "E063", "it needs exactly one of `file`, `text` and `base64`", given("{ name = \"a.txt\" }"));
    // And one that is fine passes the check.
    let dir = app("file-ok", given("{ name = \"a.txt\", text = \"hello\" }"));
    let (ok, out) = kumi(&dir, &["test"]);
    let _ = std::fs::remove_dir_all(&dir);
    assert!(ok, "{out}");
}

#[test]
fn nested_type_mistakes_are_reported() {
    const TEXT: &str = "body = { type = \"text\", max = 100 }";
    const LINE: &str = "[types.Line]\nsku = { type = \"text\", max = 20 }\nquantity = { type = \"int\", min = 1, max = 9 }\n";
    // `types` before [input], and one more input field (optional or a list, so that the
    // examples of the app still fit).
    let with = |types: &'static str, field: &'static str| {
        move |d: &Path| {
            replace(d, SPEC, "[input]", &format!("{types}\n[input]"));
            replace(d, SPEC, TEXT, &format!("{TEXT}\n{field}"));
        }
    };
    expect("e070", "E070", "`line` is not a name a type can have", with("[types.line]\nsku = { type = \"text\", max = 20 }\n", ""));
    expect("e070b", "E070", "`Output` is not a name a type can have", with("[types.Output]\nsku = { type = \"text\", max = 20 }\n", ""));
    expect("e070c", "E070", "type `Line` must be a table of fields", with("[types]\nLine = \"text\"\n", ""));
    expect("e071", "E071", "the spec declares no type `Line`", with("", "lines = { type = \"list:Line\", max_items = 3 }"));
    expect("e071b", "E071", "do not apply to a value of type `Line`", with(LINE, "line = { type = \"Line?\", max = 5 }"));
    expect("e071c", "E071", "output field `id` has type `Order`, and the spec declares no type `Order`", |d| {
        replace(d, SPEC, "id = \"int\"", "id = \"Order\"")
    });
    expect("e072", "E072", "[types.Line] field `note` is text with no maximum length", with("[types.Line]\nnote = \"text\"\n", "line = \"Line?\""));
    expect(
        "e072b",
        "E072",
        "`tags` is a list with no maximum number of items",
        with("[types.Line]\ntags = { type = \"list:text\", max = 5 }\n", "line = \"Line?\""),
    );
    expect("e030n", "E030", "list input `lines` has no maximum number of items", with(LINE, "lines = \"list:Line\""));
    expect("e073", "E073", "type `A` holds itself: A holds B holds A", with("[types.A]\nb = \"B?\"\n\n[types.B]\na = \"A?\"\n", "a = \"A?\""));
    expect(
        "e073b",
        "E073",
        "type `A` is 4 objects deep, and 3 is the most",
        with("[types.A]\nb = \"B\"\n\n[types.B]\nc = \"C\"\n\n[types.C]\nd = \"D\"\n\n[types.D]\nn = \"int\"\n", "a = \"A?\""),
    );
    expect("e074", "E074", "`doc` is a file: a type holds no files", with("[types.Line]\ndoc = { type = \"file\", max_bytes = 9 }\n", "line = \"Line?\""));
    // A nested value is the input of an action: a page is asked for by its address.
    expect("e074b", "E074", "a page takes no nested input: only an action does", |d| {
        let page = d.join("scripts/notes/pick");
        std::fs::create_dir_all(&page).unwrap();
        let spec = format!(
            "kind = \"page\"\nroute = \"GET /pick\"\nactor = \"user\"\ntitle = \"Pick\"\n\n{LINE}\n[input]\nline = \"Line?\"\n\n[output]\nn = \"int\"\n\n[effects]\n\n[[example]]\nname = \"picks\"\ninput = {{}}\nok = {{ n = 1 }}\n"
        );
        std::fs::write(page.join("spec.toml"), spec).unwrap();
        std::fs::write(page.join("body.rs"), "pub fn run(_cx: &mut Cx, _input: Input) -> Result<Output, Error> {\n    Ok(Output { n: 1 })\n}\n").unwrap();
        std::fs::write(page.join("view.html"), "<main>{{ n }}</main>\n").unwrap();
    });
    // An example that names a field the type does not have, in what it gives and in what it expects.
    let example = |input: &'static str| {
        move |d: &Path| {
            replace(d, SPEC, "[input]", &format!("{LINE}\n[input]"));
            replace(d, SPEC, TEXT, &format!("{TEXT}\nlines = {{ type = \"list:Line\", max_items = 3 }}"));
            replace(d, SPEC, "input = { body = \"hello\" }", &format!("input = {{ body = \"hello\", lines = {input} }}"));
        }
    };
    expect("e075", "E075", "`lines[1].quantitty` is not a field of type `Line`", example("[{ sku = \"a\", quantity = 1 }, { sku = \"b\", quantitty = 2 }]"));
    expect("e075b", "E075", "`line.skew` is not a field of type `Line`", |d| {
        replace(d, SPEC, "[input]", &format!("{LINE}\n[input]"));
        replace(d, SPEC, "[output]\nid = \"int\"", "[output]\nid = \"int\"\nline = \"Line?\"");
        replace(d, BODY, "Ok(Output { id })", "Ok(Output { id, line: None })");
        replace(d, SPEC, "ok = { id = 1 }", "ok = { id = 1, line = { skew = \"a\" } }");
    });
    // And one that is fine passes: an optional object beside the app's own input.
    let dir = app("nested-ok", with(LINE, "line = \"Line?\""));
    let (ok, out) = kumi(&dir, &["test"]);
    let _ = std::fs::remove_dir_all(&dir);
    assert!(ok, "{out}");
}

#[test]
fn secret_and_record_mistakes_are_reported() {
    const TEXT: &str = "body = { type = \"text\", max = 100 }";
    let with = |field: &'static str| move |d: &Path| replace(d, SPEC, TEXT, &format!("{TEXT}\n{field}"));
    // A secret is one plain text of the script's own input.
    expect("e080", "E080", "input field `pin` is marked secret, and is not a plain text", with("pin = { type = \"int\", optional = true, secret = true }"));
    expect(
        "e080b",
        "E080",
        "input field `words` is marked secret, and is not a plain text",
        with("words = { type = \"list:text\", max_items = 3, max = 9, secret = true }"),
    );
    expect("e080c", "E080", "field of type `Card` `number` is marked secret: only an input field of the script itself can be", |d| {
        replace(d, SPEC, "[input]", "[types.Card]\nnumber = { type = \"text\", max = 20, secret = true }\n\n[input]");
        replace(d, SPEC, TEXT, &format!("{TEXT}\ncard = \"Card?\""));
    });
    // What a body hands to `cx.password` as the password is marked secret, or the check says so.
    let hashes = |field: &'static str, line: &'static str| {
        move |d: &Path| {
            replace(d, SPEC, TEXT, &format!("{TEXT}\n{field}"));
            replace(d, SPEC, "write = [\"notes\"]", "write = [\"notes\"]\npassword = true");
            replace(d, BODY, "let id = cx.db.insert", &format!("{line}\n    let id = cx.db.insert"));
        }
    };
    const PW: &str = "pw = { type = \"text\", max = 50, optional = true }";
    expect(
        "e082",
        "E082",
        "input `body` is given to cx.password.hash as a password, and is not marked secret",
        hashes("", "let _ = cx.password.hash(&input.body);"),
    );
    expect(
        "e082b",
        "E082",
        "input `pw` is given to cx.password.verify as a password",
        hashes(PW, "if let Some(p) = &input.pw {\n        let _ = cx.password.verify(p, \"stored\");\n    }"),
    );
    expect(
        "e082c",
        "E082",
        "fix: add secret = true to it: body = { type = \"text\", max = 100, secret = true }",
        hashes("", "let typed = &input.body;\n    let _ = cx.password.verify_absent(typed);"),
    );
    // Marked, it passes; and what cannot be followed to an input is not guessed at.
    for (name, field, line) in [
        (
            "e082-marked",
            "pw = { type = \"text\", max = 50, optional = true, secret = true }",
            "if let Some(p) = &input.pw {\n        let _ = cx.password.hash(p);\n    }",
        ),
        ("e082-untraced", "", "let salted = format!(\"{}!\", input.body);\n    let _ = cx.password.hash(&salted);"),
    ] {
        let dir = app(name, hashes(field, line));
        let (ok, out) = kumi(&dir, &["check"]);
        let _ = std::fs::remove_dir_all(&dir);
        assert!(ok, "{name}: {out}");
    }
    // `record` says yes or no.
    expect("e081", "E081", "`record` in spec.toml must be true or false", |d| replace(d, SPEC, "actor = \"user\"", "actor = \"user\"\nrecord = \"never\""));
    // And what is right passes: a secret text, and a script that is never recorded.
    let dir = app("secret-ok", |d| {
        replace(d, SPEC, TEXT, &format!("{TEXT}\npin = {{ type = \"text\", max = 12, optional = true, secret = true }}"));
        replace(d, SPEC, "actor = \"user\"", "actor = \"user\"\nrecord = false");
    });
    let (ok, out) = kumi(&dir, &["test"]);
    let _ = std::fs::remove_dir_all(&dir);
    assert!(ok, "{out}");
}

#[test]
fn a_body_cannot_get_around_its_contract() {
    // Dropping a query result on purpose.
    expect("letunderscore", "E010", "ignores a failed query", |d| {
        replace(d, BODY, "let id = cx.db.insert(cx.actor.id, &input.body)?;", "let _ = cx.db.insert(cx.actor.id, &input.body);\n    let id = 1;")
    });
    // Reaching for the raw connection behind the declared queries.
    let dir = app("sealed", |d| replace(d, BODY, "Ok(Output { id })", "cx.db.c.batch(\"DELETE FROM tags\")?;\n    Ok(Output { id })"));
    let (ok, out) = kumi(&dir, &["check"]);
    let _ = std::fs::remove_dir_all(&dir);
    assert!(!ok && out.contains("field `c` of struct `") && out.contains("Db` is private"), "{out}");
    // A declared error nobody shows an example of.
    expect("e021", "E021", "error `too_long` has no example", |d| replace(d, SPEC, "[effects]", "[errors]\ntoo_long = 409\n\n[effects]"));
}

#[test]
fn help_is_printed_and_an_unknown_option_is_refused() {
    let dir = app("flags", |_| {});
    // `--help` after a command prints the help and runs nothing: no server is started.
    for args in [&["serve", "--help"][..], &["check", "-h"], &["--help"]] {
        let (ok, out) = kumi(&dir, args);
        assert!(ok && out.contains("usage: kumi <command> [options]") && !out.contains("listening"), "{args:?}: {out}");
    }
    // Help about one command is about that command: its entries and its options, not 17 KB.
    for args in [&["migrate", "--help"][..], &["help", "migrate"]] {
        let (ok, out) = kumi(&dir, args);
        assert!(ok && out.contains("migrate new <name>") && out.contains("migrate baseline"), "{out}");
        assert!(!out.contains("client ts") && out.len() < 1_500, "{out}");
    }
    let (_, out) = kumi(&dir, &["help", "test"]);
    for has in ["test [filter...]", "test --quick", "test --affected", "--quick           with `test`", "--dir"] {
        assert!(out.contains(has), "{has}: {out}");
    }
    let (_, out) = kumi(&dir, &["help", "check"]);
    assert!(out.contains("check [--no-compile]") && out.contains("check --affected"), "{out}");
    // A mistyped option is not taken for a filter and not ignored.
    let (ok, out) = kumi(&dir, &["check", "--frob"]);
    assert!(!ok && out.contains("unknown option `--frob`") && !out.contains("kumi check: ok"), "{out}");
    let (ok, out) = kumi(&dir, &["new", "notes/other", "--kind"]);
    assert!(!ok && out.contains("--kind needs a value"), "{out}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_db_check_compares_text_numbers_and_flags() {
    let dir = app("dbflag", |d| {
        replace(
            d,
            SPEC,
            "is = 1 }]",
            "is = 1 }, { sql = \"SELECT body = 'hello' FROM notes WHERE id = 1\", is = true }, { sql = \"SELECT body = 'x' FROM notes WHERE id = 1\", is = false }, { sql = \"SELECT body FROM notes WHERE id = 1\", is = \"hello\" }]",
        )
    });
    let (ok, out) = kumi(&dir, &["test"]);
    assert!(ok, "{out}");
    replace(&dir, SPEC, "is = false }", "is = true }");
    let (ok, out) = kumi(&dir, &["test"]);
    assert!(!ok && out.contains("db check `SELECT body = 'x' FROM notes WHERE id = 1`"), "{out}");
    replace(&dir, SPEC, "is = \"hello\" }", "is = [1] }");
    let (ok, out) = kumi(&dir, &["check"]);
    assert!(!ok && out.contains("E013") && out.contains("a whole number, text, or true/false"), "{out}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_filter_that_matches_nothing_fails() {
    let dir = app("filter", |_| {});
    let (ok, out) = kumi(&dir, &["test", "nosuchthing"]);
    assert!(!ok && out.contains("no test matches `nosuchthing`"), "{out}");
    let (ok, out) = kumi(&dir, &["test", "notes"]);
    assert!(ok && out.contains("2 tests passed"), "{out}");
    let (ok, out) = kumi(&dir, &["test", "notes/add"]);
    assert!(ok && out.contains("2 tests passed"), "{out}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_failed_example_names_the_spec_and_both_values() {
    let dir = app("failmsg", |d| replace(d, SPEC, "ok = { id = 1 }", "ok = { id = 2 }"));
    let (ok, out) = kumi(&dir, &["test"]);
    let _ = std::fs::remove_dir_all(&dir);
    assert!(!ok && out.contains("scripts/notes/add/spec.toml, example `adds a note`: output `id`: the script gave 1, the example expects 2"), "{out}");
    assert!(!out.contains("RUST_BACKTRACE"), "{out}");
}

#[test]
fn sql_mistakes_are_reported() {
    expect("e101", "E101", "has no column named text", |d| replace(d, SPEC, "(owner_id, body)", "(owner_id, text)"));
    expect("e102", "E102", "uses :body, which is not declared", |d| {
        replace(d, SPEC, "args = { owner_id = \"int\", body = \"text\" }", "args = { owner_id = \"int\" }")
    });
    expect("e104", "E104", "[query.insert] writes table `notes`", |d| replace(d, SPEC, "write = [\"notes\"]", "write = []"));
    // An UPDATE reads the table it writes: that is one problem, not two.
    let dir = app("e104once", |d| {
        replace(
            d,
            SPEC,
            "[[example]]",
            "[query.rename]\nsql = \"UPDATE tags SET name = :name WHERE id = :id\"\nargs = { name = \"text\", id = \"int\" }\nreturns = \"exec\"\n\n[[example]]",
        );
    });
    let (ok, out) = kumi(&dir, &["check"]);
    let _ = std::fs::remove_dir_all(&dir);
    assert!(!ok && out.contains("[query.rename] writes table `tags`") && out.contains("1 problem found"), "{out}");
    expect("e105", "E105", "no query reads it", |d| replace(d, SPEC, "write = [\"notes\"]", "write = [\"notes\"]\nread = [\"tags\"]"));
    expect("e106", "E106", "reads every row of `notes`", |d| {
        replace(
            d,
            SPEC,
            "[[example]]",
            "[query.by_body]\nsql = \"SELECT id FROM notes WHERE body = :body\"\nargs = { body = \"text\" }\nreturns = \"many\"\n\n[[example]]",
        );
    });
    expect("e103", "E103", "is computed, so its type must be declared", |d| {
        replace(
            d,
            SPEC,
            "[[example]]",
            "[query.n]\nsql = \"SELECT id, LENGTH(body) AS len FROM notes WHERE id = :id\"\nargs = { id = \"int\" }\nreturns = \"one?\"\n\n[[example]]",
        );
    });
    expect("e101b", "E101", "is not allowed in a script query", |d| {
        replace(d, SPEC, "INSERT INTO notes (owner_id, body) VALUES (:owner_id, :body)", "DROP TABLE notes")
    });
}

#[test]
fn a_seed_file_that_does_not_load_is_reported() {
    expect("e111", "E111", "seed.sql: does not load into schema.sql: statement 2, `INSERT INTO tags (id, label) VALUES (1, 'red')`", |d| {
        std::fs::write(d.join("kumi.toml"), "name = \"notes\"\nseed = \"seed.sql\"\n").unwrap();
        std::fs::write(d.join("seed.sql"), "INSERT INTO notes (id, owner_id, body) VALUES (1, 1, 'first');\nINSERT INTO tags (id, label) VALUES (1, 'red');\n")
            .unwrap();
    });
}

#[test]
fn who_may_call_a_script_is_one_word_or_a_list_of_roles() {
    let actor = |name: &str, value: &str, needle: &str, fix: &str| {
        let dir = app(name, |d| replace(d, SPEC, "actor = \"user\"", &format!("actor = {value}")));
        let (ok, out) = kumi(&dir, &["check"]);
        let _ = std::fs::remove_dir_all(&dir);
        assert!(!ok && out.contains("E003") && out.contains(needle) && out.contains(fix), "{name}: {out}");
    };
    // Several roles in one string, as some settings take them: the fix is the list, written out.
    actor("rolecomma", "\"role:agent,admin\"", "names several roles in one string", "fix: write them as a list: actor = [\"role:agent\", \"role:admin\"]");
    actor("rolelist1", "[\"role:agent\"]", "the actor list names 1 role; a list is for two or more", "for one role write actor = \"role:agent\"");
    actor("rolelist0", "[]", "the actor list names 0 roles", "two or more different \"role:<name>\" entries");
    actor("roledup", "[\"role:agent\", \"role:admin\", \"role:agent\"]", "the actor list names `role:agent` twice", "two or more different");
    actor("roleuser", "[\"role:agent\", \"user\"]", "the actor list holds \"user\", which is not a role", "\"public\" and \"user\" stand alone, not in a list");
    actor("rolebare", "[\"agent\", \"admin\"]", "the actor list holds \"agent\", which is not a role", "actor = [\"role:agent\", \"role:admin\"]");
    actor("rolenum", "[\"role:agent\", 7]", "an entry that is not text, which is not a role", "two or more different");
    actor("roleword", "\"admins\"", "unknown actor `admins`", "or a list of roles: actor = [\"role:agent\", \"role:admin\"]");
    // A list of two is accepted.
    let dir = app("roleok", |d| replace(d, SPEC, "actor = \"user\"", "actor = [\"role:agent\", \"role:admin\"]"));
    let (ok, out) = kumi(&dir, &["test"]);
    let _ = std::fs::remove_dir_all(&dir);
    assert!(ok && out.contains("2 tests passed"), "{out}");
}

/// After a column is renamed, the queries that still use the old name are the errors. What a
/// page whose query did not prepare reads is unknown, so nothing is said about its `watch`.
#[test]
fn a_query_that_does_not_prepare_brings_no_false_watch_error() {
    let page = |d: &Path, live: &str| {
        let s = d.join("scripts/notes/mine");
        std::fs::create_dir_all(&s).unwrap();
        std::fs::write(
            s.join("spec.toml"),
            format!("kind = \"page\"\nroute = \"GET /notes\"\nactor = \"user\"\n{live}\n\n[input]\n\n[output]\nnotes = \"rows:mine\"\n\n[effects]\nread = [\"notes\"]\n\n[query.mine]\nsql = \"SELECT id, body FROM notes WHERE owner_id = :owner_id\"\nargs = {{ owner_id = \"int\" }}\nreturns = \"many\"\nallow_scan = true\n\n[[example]]\nname = \"lists\"\ninput = {{}}\nok = {{ notes = 0 }}\n"),
        )
        .unwrap();
        std::fs::write(
            s.join("body.rs"),
            "pub fn run(cx: &mut Cx, _input: Input) -> Result<Output, Error> {\n    Ok(Output { notes: cx.db.mine(cx.actor.id)? })\n}\n",
        )
        .unwrap();
        std::fs::write(s.join("view.html"), "<ul data-live>{% for n in notes %}<li>{{ n.body }}</li>{% end %}</ul>\n").unwrap();
    };
    for (name, live) in [("watchkey", "watch = [\"notes.owner_id = actor.id\"]"), ("watchtable", "watch = [\"notes\"]"), ("watchlive", "live = true")] {
        let dir = app(name, |d| page(d, live));
        let (ok, out) = kumi(&dir, &["check"]);
        assert!(ok, "{name}: {out}");
        // The column is renamed in schema.sql; both scripts still say `body`.
        replace(&dir, "schema.sql", "body TEXT NOT NULL", "text TEXT NOT NULL");
        let (ok, out) = kumi(&dir, &["check"]);
        let _ = std::fs::remove_dir_all(&dir);
        assert!(
            !ok && out.contains("error[E101] scripts/notes/mine/spec.toml: [query.mine]") && out.contains("error[E101] scripts/notes/add/spec.toml"),
            "{name}: {out}"
        );
        assert!(
            !out.contains("E017") && !out.contains("does not read") && out.contains("2 problems found"),
            "{name}: false errors beside the real ones:\n{out}"
        );
    }
    // A watch on a table the page really does not read is still an error, with the tables it reads.
    let dir = app("watchwrong", |d| page(d, "watch = [\"tags\"]"));
    let (ok, out) = kumi(&dir, &["check"]);
    let _ = std::fs::remove_dir_all(&dir);
    assert!(
        !ok && out.contains("E017")
            && out.contains("watch names table `tags`, which this page does not read")
            && out.contains("fix: tables this page reads: notes"),
        "{out}"
    );
}

#[test]
fn a_wrong_body_fails_in_rustc_with_the_users_path() {
    let dir = app("rustc", |d| replace(d, BODY, "Ok(Output { id })", "Ok(Output { id: input.body })"));
    let (ok, out) = kumi(&dir, &["check"]);
    let _ = std::fs::remove_dir_all(&dir);
    assert!(!ok && out.contains("scripts/notes/add/body.rs:3") && out.contains("mismatched types"), "{out}");
}

#[test]
fn a_broken_invariant_fails_the_tests() {
    let dir = app("invariant", |d| {
        std::fs::write(d.join("kumi.toml"), "name = \"notes\"\n\n[[invariant]]\nname = \"no shouting\"\nsql = \"SELECT COUNT(*) FROM notes WHERE body = UPPER(body) AND body != LOWER(body)\"\nis = 0\n").unwrap();
    });
    let (ok, out) = kumi(&dir, &["test"]);
    let _ = std::fs::remove_dir_all(&dir);
    assert!(!ok && out.contains("invariant broken") && out.contains("no shouting"), "{out}");
}

#[test]
fn the_example_app_passes() {
    let (ok, out) = kumi(&repo().join("examples/invoicing"), &["test"]);
    assert!(ok, "{out}");
}
