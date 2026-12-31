//! The two engines kept in step. `kumi engines` makes every call of every script's tests
//! (each example, each of the 64 calls of the property test) once through the compiled
//! code and once in the interpreter, and compares everything a call did: the result, the
//! queued mails and jobs, the session change, the rendered page, and every row of every
//! table afterwards. Here it runs over the apps of this repository, a probe app written to
//! find where the interpreter stops, and a generated app of 300 scripts. Any difference
//! fails the suite.
//!
//!   cargo test -p kumi --test engines -- --nocapture
mod fixtures;
mod pgkit;
mod tmpkit;
use pgkit::*;
use std::path::Path;
use std::process::Command;

fn kumi(dir: &Path, args: &[&str]) -> (bool, String) {
    let out = Command::new(kumi_bin()).args(args).arg("--dir").arg(dir).output().expect("run kumi");
    (out.status.success(), format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr)))
}

/// A copy of one of the repository's apps, so that the test leaves no `.kumi` folder there.
fn copy_of(app: &str, name: &str) -> std::path::PathBuf {
    fn copy(from: &Path, to: &Path) {
        std::fs::create_dir_all(to).unwrap();
        for e in std::fs::read_dir(from).unwrap().flatten() {
            let (src, dst) = (e.path(), to.join(e.file_name()));
            if e.file_name() == ".kumi" {
                continue;
            }
            if src.is_dir() { copy(&src, &dst) } else { std::fs::copy(&src, &dst).map(|_| ()).unwrap() }
        }
    }
    let dir = tmp(name);
    copy(&repo().join(app), &dir);
    dir
}

/// The number after `"key":` in the line `kumi engines --json` prints.
fn number(out: &str, key: &str) -> usize {
    let line = out.lines().find(|l| l.starts_with("{\"event\":\"engines\"")).unwrap_or_else(|| panic!("no result line:\n{out}"));
    let at = line.find(&format!("\"{key}\":")).unwrap_or_else(|| panic!("no `{key}` in {line}")) + key.len() + 3;
    line[at..].chars().take_while(char::is_ascii_digit).collect::<String>().parse().unwrap()
}

/// Both engines over every script of the app in `dir`: `scripts` of them, `calls` calls, all identical.
fn identical(dir: &Path, scripts: usize, calls: usize) {
    let (ok, out) = kumi(dir, &["engines", "--json"]);
    assert!(ok, "the engines differ, or the interpreter did not run a script:\n{out}");
    assert!(out.contains("\"different\":[]") && out.contains("\"not_run\":[]"), "{out}");
    assert_eq!((number(&out, "scripts_identical"), number(&out, "calls_identical")), (scripts, calls), "{out}");
    // The same in words.
    let (ok, out) = kumi(dir, &["engines"]);
    assert!(ok && out.contains(&format!("kumi engines: identical · {scripts} scripts compared in both engines")), "{out}");
    assert!(out.contains(&format!("{scripts} identical ({calls} calls), 0 different, 0 not run by the interpreter")), "{out}");
}

#[test]
fn both_engines_do_the_same_on_the_invoicing_example() {
    let dir = copy_of("examples/invoicing", "engines-invoicing");
    // 25 scripts, 24 of them in both engines: the action whose form is shown again when it
    // fails and the page that holds that form among them, the three that hash and verify
    // passwords, the page that shows attached files by their signed addresses, and the one that
    // answers an invoice's lines as a CSV file. The one that takes a file is named as not run:
    // the interpreter has not been taught files.
    let (_, out) = kumi(&dir, &["engines"]);
    assert!(out.contains("kumi engines: incomplete · 25 scripts compared in both engines"), "{out}");
    assert!(out.contains("24 identical (1647 calls), 0 different, 1 not run by the interpreter"), "{out}");
    assert!(out.contains("`invoices/attach` is not run by the interpreter: spec.toml: `input.*.type` is `file`"), "{out}");
    // One script alone, by its id.
    let (ok, out) = kumi(&dir, &["engines", "invoices/send"]);
    assert!(ok && out.contains("1 scripts compared") || out.contains("1 script compared"), "{out}");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn both_engines_do_the_same_on_the_benchmark_app() {
    let dir = copy_of("bench/compare/apps/invoices/kumi", "engines-bench");
    identical(&dir, 4, 270);
    let _ = std::fs::remove_dir_all(dir);
}

/// The other apps of the comparison benchmark: a live board, and a content site whose pages
/// loop over a list inside a list (`{% for tag in tags where tag.article_id = card.id %}`).
#[test]
fn both_engines_do_the_same_on_the_board_and_the_content_site() {
    let dir = copy_of("bench/compare/apps/board/kumi", "engines-board");
    // Its examples say which live pages a call pushes and which it leaves alone: the
    // interpreter checks that with the test database's own change tracking, as the tests do.
    let (ok, out) = kumi(&dir, &["test", "--quick"]);
    assert!(ok && out.contains("18 examples and property tests of 3 scripts behaved as the spec says in kumi's interpreter"), "{out}");
    identical(&dir, 3, 207);
    // A page the call does not push, expected to be pushed: both engines fail the example
    // in the same words, and neither engine's verdict differs from the other's.
    let spec = dir.join("scripts/boards/update_task/spec.toml");
    let text = std::fs::read_to_string(&spec).unwrap();
    let left_alone = "{ page = \"boards/show\", input = { id = 2 }, not = true }";
    assert!(text.contains(left_alone), "the board's example no longer says which page is left alone");
    std::fs::write(&spec, text.replace(left_alone, "{ page = \"boards/show\", input = { id = 2 } }")).unwrap();
    let said = "the example expects the call to push the live page boards/show with id = 2, and it does not: that page watches [\"boards.id=2\", \"tasks.board_id=2\", \"users\"]; the call changed [\"boards\", \"boards.id=1\", \"tasks\", \"tasks.board_id=1\"]";
    let (ok, quick) = kumi(&dir, &["test", "--quick"]);
    assert!(!ok && quick.contains(said) && quick.contains("did not behave as the spec says, in kumi's interpreter"), "{quick}");
    let (ok, out) = kumi(&dir, &["test"]);
    assert!(!ok && !out.contains("E901") && out.contains("tests failed in shard `boards`") && out.matches(said).count() >= 2, "{out}");
    // And a call that pushes, expected to push nothing.
    let pushed = text.find("pushes = [\n").expect("an example with a list of pushes");
    let end = pushed + text[pushed..].find("]\n").unwrap() + 2;
    std::fs::write(&spec, format!("{}pushes = []\n{}", &text[..pushed], &text[end..])).unwrap();
    let said = "what the call pushes to live pages: the script gave [\"boards\", \"boards.id=1\", \"tasks\", \"tasks.board_id=1\"], the example expects []";
    let (ok, quick) = kumi(&dir, &["test", "--quick"]);
    assert!(!ok && quick.contains(said), "{quick}");
    let (ok, out) = kumi(&dir, &["test"]);
    assert!(!ok && !out.contains("E901") && out.matches(said).count() >= 2, "{out}");
    let _ = std::fs::remove_dir_all(dir);
    let dir = copy_of("bench/compare/apps/content/kumi", "engines-content");
    let (ok, out) = kumi(&dir, &["engines", "--json"]);
    // Its pages fetch tags with `IN (:ids)` and return a list of texts. The article collects
    // its paragraphs into a type it names at the call, which the interpreter runs, so all
    // five scripts agree on every call and none is left out.
    assert!(ok && out.contains("\"different\":[]") && out.contains("\"not_run\":[]"), "{out}");
    assert_eq!((number(&out, "scripts_identical"), number(&out, "calls_identical")), (5, 347), "{out}");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn both_engines_do_the_same_on_the_probe_app_and_the_interpreter_refuses_the_rest() {
    let dir = tmp("engines-probe");
    let names = fixtures::probe_app(&dir, "bodies");
    let (ok, out) = kumi(&dir, &["engines", "--json"]);
    // Refusing is not agreeing: the command does not report success.
    assert!(!ok, "{out}");
    assert!(out.contains("\"different\":[]"), "the engines differ on a probe body:\n{out}");
    // Exactly the bodies known to be outside the interpreter are refused, each for its
    // reason; every other one ran in both engines with the same results, panics included.
    let reason_of = |name: &str| -> Option<&str> {
        let at = out.find(&format!("{{\"script\":\"p/{name}\",\"reason\":\""))?;
        out[at..].split("\"reason\":\"").nth(1)
    };
    let refused: Vec<&str> = names.iter().map(String::as_str).filter(|n| reason_of(n).is_some()).collect();
    let mut expected: Vec<&str> = fixtures::REFUSED.iter().map(|(n, _)| *n).collect();
    expected.sort();
    assert_eq!(refused, expected, "{out}");
    for (name, reason) in fixtures::REFUSED {
        let said = reason_of(name).unwrap_or_default();
        assert!(said.starts_with(reason) || said.contains(reason), "{name} was refused for another reason: {}", &said[..said.len().min(200)]);
    }
    let ran = names.len() - fixtures::REFUSED.len();
    // Two examples and 64 property calls each.
    assert_eq!((number(&out, "scripts_identical"), number(&out, "calls_identical")), (ran, ran * 66), "{out}");
    assert!(ran >= 53, "the probe app lost bodies: {ran} ran");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn both_engines_do_the_same_on_a_generated_app_of_300_scripts() {
    let dir = tmp("engines-scale");
    let made = Command::new("python3").arg(repo().join("bench/gen_scale.py")).arg(&dir).output();
    let Ok(made) = made else {
        println!("skipped: python3 is not installed, so the 300-script app was not generated");
        return;
    };
    assert!(made.status.success(), "{}", String::from_utf8_lossy(&made.stderr));
    // 300 scripts: three examples and 64 property calls each.
    identical(&dir, 300, 20_100);
    let _ = std::fs::remove_dir_all(dir);
}

/// Pages: the parts of a page the interpreter writes out a second time (the layout's two
/// halves, a title made from the output, the live wrapping, every tag and filter).
#[test]
fn both_engines_render_the_same_pages() {
    let dir = tmp("engines-pages");
    write(&dir, "kumi.toml", "name = \"pages\"\nseed = \"seed.sql\"\n");
    write(
        &dir,
        "schema.sql",
        "CREATE TABLE notes (id INTEGER PRIMARY KEY, owner_id INTEGER NOT NULL, title TEXT NOT NULL, body TEXT, cents INTEGER NOT NULL, at_ms INTEGER NOT NULL, done INTEGER NOT NULL);\nCREATE INDEX notes_owner ON notes (owner_id);\n",
    );
    write(
        &dir,
        "seed.sql",
        "INSERT INTO notes (id, owner_id, title, body, cents, at_ms, done) VALUES (1, 1, 'A <b> & \"c\"', NULL, 123456, 1800000000000, 0), (2, 1, 'é日', 'x y/z?', -5, 0, 1), (3, 2, '', 'b', 0, 86400000, 0);\n",
    );
    write(
        &dir,
        "layouts/main.html",
        "<!doctype html><html><head><title>{{ title }} · Notes</title></head><body><h1>{{ title }}</h1>{{ content }}<footer>f</footer></body></html>\n",
    );
    write(&dir, "layouts/plain.html", "<main>{{ content }}</main>\n");
    let list = |extra: &str| {
        format!(
            "kind = \"page\"\nroute = \"GET /ROUTE\"\nactor = \"user\"\n{extra}\n[input]\nowner = {{ type = \"int\", min = 1, max = 3 }}\n\n[output]\nnotes = \"rows:notes\"\nfirst = \"row?:first\"\ncount = \"int\"\nlabel = \"text?\"\nempty = \"bool\"\n\n[effects]\nread = [\"notes\"]\n\n[query.notes]\nsql = \"SELECT id, title, body, cents, at_ms, done FROM notes WHERE owner_id = :owner ORDER BY id\"\nargs = {{ owner = \"int\" }}\nreturns = \"many\"\n\n[query.first]\nsql = \"SELECT id, title, body, cents FROM notes WHERE owner_id = :owner ORDER BY id LIMIT 1\"\nargs = {{ owner = \"int\" }}\nreturns = \"one?\"\n\n[[example]]\nname = \"shows the owner's notes\"\nseed = \"INSERT INTO notes (id, owner_id, title, body, cents, at_ms, done) VALUES (1, 1, 'T <1>', 'b', 250, 0, 1)\"\ninput = {{ owner = 1 }}\nok = {{ count = 1, notes = 1, first = true, empty = false }}\nhtml_contains = [\"T &lt;1&gt;\", \"2.50\"]\n\n[[example]]\nname = \"shows nothing for an owner without notes\"\ninput = {{ owner = 3 }}\nok = {{ count = 0, first = false, empty = true }}\nhtml_contains = [\"nothing\"]\n"
        )
    };
    let body = "pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {\n    let notes = cx.db.notes(input.owner)?;\n    let first = cx.db.first(input.owner)?;\n    let count = notes.len() as i64;\n    let label = first.as_ref().map(|f| format!(\"{} & co\", f.title));\n    Ok(Output { empty: notes.is_empty(), notes, first, count, label })\n}\n";
    let view = "<ul data-x>{% for n in notes %}<li>{{ n.id }} {{ n.title }} {{ n.body }} {{ n.cents | money }} {{ n.at_ms | date }} {{ n.at_ms | datetime }} <a href=\"/n?t={{ n.title | url }}\">{% if n.done %}done{% else %}open{% end %}</a>{% if n.body %}!{% end %}{% if not n.body %}?{% end %}</li>{% end %}</ul>\n{% if first %}<p>{{ first.title }} {{ first.cents | money }}</p>{% else %}<p>nothing</p>{% end %}{% if not first %}<i>none</i>{% end %}\n{% if count %}<b>{{ count }}</b>{% end %}{% if label %}<u>{{ label }}</u>{% end %}{% if not empty %}<s>{{ empty }}</s>{% end %}{% if notes %}some{% end %}{% if not notes %}no rows{% end %}\n{% for n in notes %}{% for m in notes where m.id = n.id %}[{{ m.id }}]{% end %}{% for m in notes where n.body = m.body %}({{ m.id }}){% end %}{% end %}{% for m in notes where m.id = count %}<i>{{ m.title }}</i>{% end %}\n";
    let pages: [(&str, String, &str); 5] = [
        // A fixed title in a layout.
        ("fixed", list("title = \"All <notes>\"\nlayout = \"main\"\n").replace("ROUTE", "fixed"), view),
        // A title made from the output, shown twice by the layout.
        ("titled", list("title = \"{{ count }} notes{% if label %}: {{ label }}{% end %}\"\nlayout = \"main\"\n").replace("ROUTE", "titled"), view),
        // Live, in a layout, nothing marked: the whole view is the part to refresh.
        ("live", list("title = \"Live\"\nlayout = \"main\"\nwatch = [\"notes.owner_id = input.owner\"]\n").replace("ROUTE", "live"), view),
        // Live, in a layout without a body tag.
        ("plain", list("title = \"Plain\"\nlayout = \"plain\"\nlive = true\n").replace("ROUTE", "plain"), view),
        // Live, no layout: the view marks the part itself.
        (
            "marked",
            list("title = \"{{ count }}\"\nlive = true\n").replace("ROUTE", "marked"),
            "<main data-live>{% for n in notes %}{{ n.title }}{% end %}{% if not first %}nothing{% end %}{% if first %}{{ first.title }} 2.50{% end %}</main>\n",
        ),
    ];
    for (name, spec, view) in &pages {
        script(&dir, &format!("notes/{name}"), spec, body);
        write(&dir, &format!("scripts/notes/{name}/view.html"), view);
    }
    // First that this is an app both tests of which pass: then that the engines agree on it.
    let (ok, out) = kumi(&dir, &["test", "--fresh"]);
    assert!(ok && out.contains("15 tests passed"), "{out}");
    assert!(!out.contains("E901"), "{out}");
    // Five pages: two examples and 64 property calls each.
    identical(&dir, 5, 330);
    let _ = std::fs::remove_dir_all(dir);
}

/// What generated code does around a body, which the interpreter writes out a second time:
/// who may call (public, a user, one role, several roles, with and without a declared
/// `forbidden`), trimming and the rules of every kind of input, each kind of query result,
/// the payload of a queued job with every kind of argument, mail and the session.
#[test]
fn both_engines_treat_callers_inputs_queries_and_effects_alike() {
    let dir = tmp("engines-around");
    write(
        &dir,
        "kumi.toml",
        "name = \"around\"\nseed = \"seed.sql\"\n\n[fixtures]\nrows = \"INSERT INTO things (id, owner_id, name, note, done) VALUES (1, 1, 'one', NULL, 0), (2, 1, 'two', 'n', 1)\"\n",
    );
    write(
        &dir,
        "schema.sql",
        "CREATE TABLE things (id INTEGER PRIMARY KEY, owner_id INTEGER NOT NULL, name TEXT NOT NULL, note TEXT, done INTEGER NOT NULL);\nCREATE INDEX things_owner ON things (owner_id);\n",
    );
    write(
        &dir,
        "seed.sql",
        "INSERT INTO things (id, owner_id, name, note, done) VALUES (1, 1, 'one', NULL, 0), (2, 1, 'two', 'n', 1), (3, 2, 'three', '', 0), (4, 4, 'four', 'x', 1);\n",
    );
    let queries = r#"
[query.name_of]
sql = "SELECT name FROM things WHERE id = :id"
args = { id = "int" }
returns = "scalar:text?"

[query.note_of]
sql = "SELECT note FROM things WHERE id = :id AND note IS NOT NULL"
args = { id = "int" }
returns = "scalar:text"

[query.done_of]
sql = "SELECT done FROM things WHERE id = :id"
args = { id = "int" }
returns = "scalar:bool?"

[query.count_of]
sql = "SELECT COUNT(*) FROM things WHERE owner_id = :owner"
args = { owner = "int" }
returns = "scalar:int"

[query.thing]
sql = "SELECT id, owner_id, name, note, done FROM things WHERE id = :id"
args = { id = "int" }
returns = "one"

[query.maybe_thing]
sql = "SELECT id, name, note FROM things WHERE id = :id AND owner_id = :owner"
args = { id = "int", owner = "int" }
returns = "one?"

[query.mine]
sql = "SELECT id, name, note, done FROM things WHERE owner_id = :owner ORDER BY id"
args = { owner = "int" }
returns = "many"

[query.add]
sql = "INSERT INTO things (owner_id, name, note, done) VALUES (:owner, :name, :note, :done)"
args = { owner = "int", name = "text", note = "text?", done = "bool" }
returns = "id"

[query.rename]
sql = "UPDATE things SET name = :name WHERE owner_id = :owner AND name != :name"
args = { name = "text", owner = "int" }
returns = "exec"
"#;
    let inputs = r#"
[input]
id = { type = "int", min = 1, max = 6 }
name = { type = "text", min = 2, max = 12, trim = true }
nick = { type = "text", max = 8, optional = true, trim = true }
kind = { type = "text", one_of = ["a", "b", "c"] }
n = { type = "int", min = -3, max = 3, optional = true }
flag = "bool"
maybe = { type = "bool", optional = true }

[output]
text = "text"
count = "int"
"#;
    // Everything a body can read and queue, written into the output or the tables.
    let body = |who: &str| {
        format!(
            "pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {{\n    let who: i64 = {who};\n    let name = cx.db.name_of(input.id)?;\n    let done = cx.db.done_of(input.id)?;\n    let found = cx.db.maybe_thing(input.id, who)?;\n    if input.kind == \"c\" && found.is_none() {{\n        return Err(Error::Missing);\n    }}\n    let mine = cx.db.mine(who)?;\n    let added = cx.db.add(who, &input.name, input.nick.as_deref(), input.flag)?;\n    let renamed = cx.db.rename(&input.name, who)?;\n    let note = if input.kind == \"b\" {{ cx.db.note_of(input.id)? }} else {{ String::new() }};\n    let first = if input.maybe == Some(true) {{ cx.db.thing(input.id)?.name }} else {{ String::new() }};\n    cx.mail.send(&format!(\"{{}}@example.com\", input.name), \"Hi\", &format!(\"{{:?}} {{:?}}\", input.nick, input.n));\n    cx.jobs.things_later(input.n.unwrap_or(0) * 1000, added, &input.name, input.nick.as_deref(), input.n, input.flag, input.maybe);\n    if input.flag {{\n        cx.session.sign_in(added, &input.kind);\n    }} else if input.maybe == Some(false) {{\n        cx.session.sign_out();\n    }}\n    if input.kind == \"b\" {{\n        cx.session.end_all(who);\n        cx.session.end_all(input.id);\n        cx.session.end_all(who);\n    }}\n    let count = cx.db.count_of(who)? + mine.len() as i64 + renamed as i64;\n    Ok(Output {{ text: format!(\"{{:?}} {{:?}} {{:?}} {{note}} {{first}} {{}}\", name, done, found.map(|f| (f.id, f.name, f.note)), cx.now), count }})\n}}\n"
        )
    };
    let script_of = |actor: &str, errors: &str, example_actor: &str| {
        format!(
            "kind = \"action\"\nroute = \"POST /ROUTE\"\nactor = {actor}\n{inputs}\n[errors]\nmissing = 404\n{errors}\n[effects]\nwrite = [\"things\"]\nmail = true\nsession = true\njobs = [\"things/later\"]\n{queries}\n[[example]]\nname = \"adds a thing\"\nfixtures = [\"rows\"]\n{example_actor}input = {{ id = 2, name = \"  new one \", nick = \" \", kind = \"a\", flag = true }}\nok = {{ count = 7 }}\nmails = 1\njobs = 1\nsession = \"signed_in\"\n\n[[example]]\nname = \"a name that is too short once trimmed\"\n{example_actor}input = {{ id = 2, name = \" x          \", kind = \"a\", flag = false }}\nerr = \"invalid\"\n\n[[example]]\nname = \"a missing thing\"\n{example_actor}input = {{ id = 6, name = \"abc\", kind = \"c\", n = -3, flag = false, maybe = false }}\nerr = \"missing\"\n"
        )
    };
    let scripts: [(&str, &str, &str, &str, &str); 5] = [
        ("by_user", "\"user\"", "", "", "cx.actor.id"),
        ("by_public", "\"public\"", "", "actor = { id = 1 }\n", "cx.actor.as_ref().map_or(1, |a| a.id)"),
        ("by_role", "\"role:agent\"", "", "", "cx.actor.id"),
        ("by_roles", "[\"role:agent\", \"role:admin\"]", "", "", "if cx.actor.role == \"admin\" { 1 } else { cx.actor.id }"),
        // The script declares `forbidden` itself, and returns it for a caller it does not like.
        ("by_roles_own", "[\"role:agent\", \"role:admin\"]", "forbidden = 403\n", "", "cx.actor.id"),
    ];
    for (name, actor, errors, example_actor, who) in scripts {
        let mut spec = script_of(actor, errors, example_actor).replace("ROUTE", name);
        let mut text = body(who);
        if name == "by_roles_own" {
            text = text.replace(
                "    let name = cx.db.name_of",
                "    if cx.actor.id == 3 {\n        return Err(Error::Forbidden);\n    }\n    let name = cx.db.name_of",
            );
            spec.push_str("\n[[example]]\nname = \"refuses caller 3\"\nactor = { id = 3, role = \"admin\" }\ninput = { id = 2, name = \"abc\", kind = \"a\", flag = false }\nerr = \"forbidden\"\n");
        }
        if name != "by_public" {
            spec.push_str("\n[[example]]\nname = \"nobody signed in\"\nanonymous = true\ninput = { id = 2, name = \"abc\", kind = \"a\", flag = false }\nerr = \"unauthorized\"\n");
        }
        if name.starts_with("by_role") {
            spec.push_str("\n[[example]]\nname = \"the wrong role\"\nactor = { id = 1, role = \"user\" }\ninput = { id = 2, name = \"abc\", kind = \"a\", flag = false }\nerr = \"forbidden\"\n");
        }
        script(&dir, &format!("things/{name}"), &spec, &text);
    }
    // The job the others queue: every kind of argument is in its payload.
    script(
        &dir,
        "things/later",
        "kind = \"job\"\n\n[input]\nid = \"int\"\nname = { type = \"text\", max = 12 }\nnick = { type = \"text\", max = 8, optional = true }\nn = { type = \"int\", optional = true }\nflag = \"bool\"\nmaybe = { type = \"bool\", optional = true }\n\n[output]\n\n[effects]\nwrite = [\"things\"]\n\n[query.rename]\nsql = \"UPDATE things SET name = :name WHERE id = :id\"\nargs = { name = \"text\", id = \"int\" }\nreturns = \"exec\"\n\n[[example]]\nname = \"renames\"\nfixtures = [\"rows\"]\ninput = { id = 1, name = \"later\", flag = true }\nok = {}\ndb = [{ sql = \"SELECT name FROM things WHERE id = 1\", is = \"later\" }]\n",
        "pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {\n    if input.flag || input.maybe.is_some() || input.n.is_some() || input.nick.is_some() {\n        cx.db.rename(&input.name, input.id)?;\n    }\n    Ok(Output {})\n}\n",
    );
    // The examples hold in the compiled tests (the property tests need not: a `one` query
    // with no row is a database error, on purpose), and both engines agree on every call.
    let (_, out) = kumi(&dir, &["test", "example_"]);
    assert!(out.contains("24 tests passed"), "{out}");
    assert!(!out.contains("E901"), "{out}");
    identical(&dir, 6, 6 * 64 + 24);
    let _ = std::fs::remove_dir_all(dir);
}

/// Lists (as input with rules for the list and for each item, in `IN (:ids)`, as output and
/// in a job's payload) and what an example can say besides a value: an input a request would
/// be refused for, a field that must be absent, how many rows a statement returns, a list by
/// its items or by its length, a text a page must not hold.
#[test]
fn both_engines_do_the_same_on_lists_and_on_what_examples_can_assert() {
    let dir = tmp("engines-lists");
    write(&dir, "kumi.toml", "name = \"lists\"\nseed = \"seed.sql\"\n");
    write(
        &dir,
        "schema.sql",
        "CREATE TABLE visits (id INTEGER PRIMARY KEY, day TEXT NOT NULL, note TEXT);\nCREATE TABLE marks (id INTEGER PRIMARY KEY, visit_id INTEGER NOT NULL REFERENCES visits (id), tag TEXT NOT NULL);\nCREATE INDEX marks_visit ON marks (visit_id);\n",
    );
    write(
        &dir,
        "seed.sql",
        "INSERT INTO visits (id, day, note) VALUES (1, 'mon', NULL), (2, 'tue', 'x'), (3, 'wed', NULL);\nINSERT INTO marks (visit_id, tag) VALUES (1, 'a'), (1, 'b'), (3, 'c');\n",
    );
    script(
        &dir,
        "w/plan",
        r#"kind = "action"
route = "POST /plan"
actor = "public"

[input]
day = { type = "text", max = 9 }
ids = { type = "list:int", max_items = 5, min = 1, max = 9 }
tags = { type = "list:text", max_items = 3, max = 10, trim = true, min_items = 1 }
note = { type = "text", max = 20, optional = true }
loud = "bool"

[output]
id = "int"
seen = "int"
tags = "list:text"
ids = "list:int"
note = "text?"

[errors]
empty = 400

[effects]
write = ["visits", "marks"]
jobs = ["w/later"]

[query.add]
sql = "INSERT INTO visits (day, note) VALUES (:day, :note)"
args = { day = "text", note = "text?" }
returns = "id"

[query.mark]
sql = "INSERT INTO marks (visit_id, tag) VALUES (:visit_id, :tag)"
args = { visit_id = "int", tag = "text" }
returns = "id"

[query.among]
sql = "SELECT COUNT(*) FROM visits WHERE id IN (:ids)"
args = { ids = "list:int" }
returns = "scalar:int"

[query.tagged]
sql = "SELECT COUNT(*) FROM marks WHERE tag IN (:tags) AND visit_id != :not"
args = { tags = "list:text", not = "int" }
returns = "scalar:int"
allow_scan = true

[[example]]
name = "plans a visit"
seed = "INSERT INTO visits (id, day) VALUES (1, 'mon')"
input = { day = "fri", ids = [1, 2, 9], tags = [" a ", "b", "  "], loud = true }
ok = { id = 2, seen = 2, tags = ["a", "b"], ids = 3 }
absent = ["note"]
jobs = 1
db = [{ sql = "SELECT id FROM visits", rows = 2 }, { sql = "SELECT id FROM marks WHERE visit_id = 2", rows = 2 }, { sql = "SELECT COUNT(*) FROM marks", is = 2 }]

[[example]]
name = "a list by how many it holds"
input = { day = "sat", tags = ["a"] }
ok = { tags = 1, ids = [] }

[[example]]
name = "leaves the day out"
input = { tags = ["a"] }
err = "invalid"
db = [{ sql = "SELECT id FROM visits", rows = 0 }]

[[example]]
name = "tags that are all blank"
input = { day = "sun", tags = [" ", ""] }
err = "invalid"

[[example]]
name = "too many ids"
input = { day = "sun", tags = ["a"], ids = [1, 2, 3, 4, 5, 6] }
err = "invalid"

[[example]]
name = "an id that is too large"
input = { day = "sun", tags = ["a"], ids = [1, 10] }
err = "invalid"

[[example]]
name = "refuses the tag none"
input = { day = "sun", tags = ["none"], ids = [3] }
err = "empty"
db = [{ sql = "SELECT id FROM visits", rows = 0 }]
"#,
        "pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {\n    if input.tags.iter().any(|t| t == \"none\") {\n        return Err(Error::Empty);\n    }\n    let id = cx.db.add(&input.day, input.note.as_deref())?;\n    for tag in &input.tags {\n        cx.db.mark(id, tag)?;\n    }\n    let seen = cx.db.among(&input.ids)? + cx.db.tagged(&input.tags, id)?;\n    cx.jobs.w_later(0, &input.ids, &input.tags, input.loud);\n    Ok(Output { id, seen, tags: input.tags, ids: input.ids, note: input.note })\n}\n",
    );
    script(
        &dir,
        "w/later",
        "kind = \"job\"\n\n[input]\nids = { type = \"list:int\", max_items = 5 }\ntags = { type = \"list:text\", max_items = 3, max = 10 }\nloud = \"bool\"\n\n[output]\nhow_many = \"int\"\n\n[effects]\n\n[[example]]\nname = \"counts\"\ninput = { ids = [1, 2], tags = [\"a\"] }\nok = { how_many = 3 }\n",
        "pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {\n    let _ = (cx, input.loud);\n    Ok(Output { how_many: (input.ids.len() + input.tags.len()) as i64 })\n}\n",
    );
    script(
        &dir,
        "w/board",
        "kind = \"page\"\nroute = \"GET /board\"\nactor = \"public\"\ntitle = \"Board\"\n\n[input]\nids = { type = \"list:int\", max_items = 4 }\n\n[output]\nvisits = \"rows:visits\"\ndays = \"list:text\"\n\n[effects]\nread = [\"visits\"]\n\n[query.visits]\nsql = \"SELECT id, day, note FROM visits WHERE id IN (:ids) ORDER BY id\"\nargs = { ids = \"list:int\" }\nreturns = \"many\"\n\n[[example]]\nname = \"shows the visits asked for\"\nseed = \"INSERT INTO visits (id, day, note) VALUES (1, 'mon', NULL), (2, 'tue', 'x')\"\ninput = { ids = [2, 7] }\nok = { visits = 1, days = [\"tue\"] }\nhtml_contains = [\"<li>tue</li>\"]\nhtml_lacks = [\"mon\"]\n\n[[example]]\nname = \"shows nothing without ids\"\ninput = {}\nok = { visits = 0, days = 0 }\nhtml_lacks = [\"<li>\"]\n",
        "pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {\n    let visits = cx.db.visits(&input.ids)?;\n    let days: Vec<String> = visits.iter().map(|v| v.day.clone()).collect();\n    Ok(Output { visits, days })\n}\n",
    );
    write(
        &dir,
        "scripts/w/board/view.html",
        "<ul>{% for d in days %}<li>{{ d }}</li>{% end %}</ul>{% for v in visits %}<p>{{ v.id }} {{ v.note }}</p>{% end %}\n",
    );
    // All of it holds in the compiled tests, and the engines agree on every call.
    let (ok, out) = kumi(&dir, &["test", "--fresh"]);
    assert!(ok && out.contains("13 tests passed"), "{out}");
    assert!(!out.contains("E901") && out.contains("kumi test: preliminary: 13 examples and property tests of 3 scripts behaved"), "{out}");
    identical(&dir, 3, 3 * 64 + 10);
    let _ = std::fs::remove_dir_all(dir);
}

/// Dates and times: as input and output, as columns, query arguments and one-value results, in
/// a job's payload and in a view with its filters, with every method a body has for them.
/// The interpreter holds the runtime's own `Date` and `DateTime` and calls their methods.
#[test]
fn both_engines_do_the_same_on_dates_and_times() {
    let dir = tmp("engines-dates");
    write(
        &dir,
        "kumi.toml",
        r####"name = "dates"
seed = "seed.sql"
"####,
    );
    write(
        &dir,
        "schema.sql",
        r####"CREATE TABLE visits (id INTEGER PRIMARY KEY, day TEXT NOT NULL, at TEXT, note TEXT NOT NULL);
"####,
    );
    write(
        &dir,
        "scripts/d/book/body.rs",
        r####"pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let today = Date::from_ms(cx.now);
    if input.day < Date::new(2000, 1, 1).unwrap_or(today) {
        return Err(Error::Past);
    }
    let day = input.day.plus_days(-input.back);
    let at = input.at.map(|t| t.plus_ms(input.back * 1000));
    let id = cx.db.add(day, at, &format!("{day} {}", day.weekday()))?;
    let stored = cx.db.visit(id)?;
    let facts = format!(
        "{}-{}-{} w{} s{} {} since {} | {:?} | {} {}:{}:{} {} | {:?} {:?} {}",
        day.year(),
        day.month(),
        day.day(),
        day.weekday(),
        day.start_ms(),
        day.start(),
        day.days_since(today),
        stored.as_ref().map(|v| (v.day, v.at)),
        at.map(|t| t.ms()).unwrap_or(0),
        at.map(|t| t.hour()).unwrap_or(-1),
        at.map(|t| t.minute()).unwrap_or(-1),
        at.map(|t| t.second()).unwrap_or(-1),
        at.map(|t| t.date().to_string()).unwrap_or(String::new()),
        Date::parse("2024-02-30"),
        DateTime::parse("2024-02-29 23:59"),
        at.map(|t| t.ms_since(DateTime::from_ms(cx.now))).unwrap_or(0) > 0 || day > today,
    );
    cx.jobs.d_later(0, day, at);
    Ok(Output { id, day, at, first: cx.db.first()?, facts })
}
"####,
    );
    write(
        &dir,
        "scripts/d/book/spec.toml",
        r####"kind = "action"
route = "POST /book"
actor = "public"

[input]
day = "date"
at = "datetime?"
back = { type = "int", min = -40000, max = 40000 }

[output]
id = "int"
day = "date"
at = "datetime?"
first = "date?"
facts = "text"

[errors]
past = 400

[effects]
write = ["visits"]
jobs = ["d/later"]

[query.add]
sql = "INSERT INTO visits (day, at, note) VALUES (:day, :at, :note)"
args = { day = "date", at = "datetime?", note = "text" }
returns = "id"

[query.first]
sql = "SELECT MIN(day) FROM visits"
returns = "scalar:date?"
allow_scan = true

[query.visit]
sql = "SELECT id, day, at FROM visits WHERE id = :id"
args = { id = "int" }
returns = "one?"
cols = { day = "date", at = "datetime?" }

[[example]]
name = "books a day"
input = { day = 2026-12-31, at = "2026-12-31T09:30:15+02:00", back = 3 }
ok = { id = 1, day = "2026-12-28", at = 2026-12-31T07:30:18Z, first = "2026-12-28" }
jobs = 1
db = [{ sql = "SELECT day FROM visits", is = "2026-12-28" }]

[[example]]
name = "without a time"
input = { day = "2024-03-01", back = 1 }
ok = { day = "2024-02-29" }
absent = ["at"]

[[example]]
name = "a day long ago"
input = { day = "1999-12-31", back = 0 }
err = "past"

[[example]]
name = "leaves the day out"
input = { back = 1 }
err = "invalid"
"####,
    );
    write(
        &dir,
        "scripts/d/later/body.rs",
        r####"pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let _ = (cx, input.at);
    Ok(Output { day: input.day.plus_days(1) })
}
"####,
    );
    write(
        &dir,
        "scripts/d/later/spec.toml",
        r####"kind = "job"

[input]
day = "date"
at = "datetime?"

[output]
day = "date"

[effects]

[[example]]
name = "works"
input = { day = "2026-01-02" }
ok = { day = "2026-01-03" }
"####,
    );
    write(
        &dir,
        "scripts/d/list/body.rs",
        r####"pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let from = input.from.unwrap_or(Date::from_ms(0));
    Ok(Output { visits: cx.db.visits(from)?, from: input.from, now: DateTime::from_ms(cx.now) })
}
"####,
    );
    write(
        &dir,
        "scripts/d/list/spec.toml",
        r####"kind = "page"
route = "GET /visits"
actor = "public"
title = "Visits"

[input]
from = "date?"

[output]
visits = "rows:visits"
from = "date?"
now = "datetime"

[effects]
read = ["visits"]

[query.visits]
sql = "SELECT id, day, at FROM visits WHERE day >= :from ORDER BY day"
args = { from = "date" }
returns = "many"
cols = { day = "date", at = "datetime?" }
allow_scan = true

[[example]]
name = "lists the visits"
seed = "INSERT INTO visits (id, day, at, note) VALUES (1, '2026-12-04', '2026-12-04T09:30:00.000Z', 'a'), (2, '2024-02-29', NULL, 'b')"
input = { from = "2025-01-01" }
ok = { visits = 1, from = "2025-01-01" }
html_contains = ["<b>2026-12-04</b>", "2026-12-04 09:30", "2026-12-04T09:30:00.000Z"]
html_lacks = ["2024-02-29"]
"####,
    );
    write(
        &dir,
        "scripts/d/list/view.html",
        r####"<p>{{ from }} {{ now }} {{ now | date }} {{ now | iso }}</p>{% for v in visits %}<b>{{ v.day }}</b> {{ v.day | date }} {% if v.at %}{{ v.at }} {{ v.at | datetime }} {{ v.at | date }} <time datetime="{{ v.at | iso }}">x</time>{% else %}no time{% end %}{% end %}
"####,
    );
    write(
        &dir,
        "seed.sql",
        r####"INSERT INTO visits (id, day, at, note) VALUES (1, '2026-12-04', '2026-12-04T09:30:00.000Z', 'a'), (2, '2024-02-29', NULL, 'b');
"####,
    );
    let (ok, out) = kumi(&dir, &["test", "--fresh"]);
    assert!(ok && out.contains("9 tests passed"), "{out}");
    assert!(!out.contains("E901") && out.contains("kumi test: preliminary: 9 examples and property tests of 3 scripts behaved"), "{out}");
    identical(&dir, 3, 198);
    let _ = std::fs::remove_dir_all(dir);
}

/// What an example may show of a refused input, the rows an example starts from held to the
/// invariants before the call, and the built-in `Unauthorized` and `Forbidden` a body may
/// return: in both engines, with the same verdict and, where one fails, the same words.
#[test]
fn both_engines_do_the_same_on_refused_inputs_seeds_and_the_built_in_errors() {
    let dir = tmp("engines-refused");
    write(
        &dir,
        "kumi.toml",
        r####"name = "ergo"

[[invariant]]
name = "an invoice total equals the sum of its lines"
sql = "SELECT COUNT(*) FROM invoices WHERE total != (SELECT COALESCE(SUM(amount), 0) FROM lines WHERE lines.invoice_id = invoices.id)"
is = 0
"####,
    );
    write(
        &dir,
        "schema.sql",
        r####"CREATE TABLE users (id INTEGER PRIMARY KEY, name TEXT NOT NULL);
CREATE TABLE invoices (id INTEGER PRIMARY KEY, owner_id INTEGER NOT NULL REFERENCES users (id), status TEXT NOT NULL DEFAULT 'draft', total INTEGER NOT NULL DEFAULT 0);
CREATE INDEX invoices_owner ON invoices (owner_id);
CREATE TABLE lines (id INTEGER PRIMARY KEY, invoice_id INTEGER NOT NULL REFERENCES invoices (id), amount INTEGER NOT NULL);
CREATE INDEX lines_invoice ON lines (invoice_id);
"####,
    );
    write(
        &dir,
        "scripts/invoices/add_line/body.rs",
        r####"pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let Some(invoice) = cx.db.invoice(input.id, cx.actor.id)? else { return Err(Error::NotFound) };
    if input.urgent && input.day.is_none() && input.note.is_none() {
        return Err(Error::Forbidden);
    }
    cx.db.add(invoice.id, input.amount)?;
    cx.db.raise(invoice.id, input.amount)?;
    Ok(Output { total: invoice.total + input.amount })
}
"####,
    );
    write(
        &dir,
        "scripts/invoices/add_line/spec.toml",
        r####"kind = "action"
route = "POST /invoices/:id/lines"
actor = "user"

[input]
id = { type = "int", min = 1 }
amount = { type = "int", min = 1, max = 1000000 }
note = { type = "text", max = 100, optional = true }
urgent = "bool"
day = "date?"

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

[[example]]
name = "an amount is required"
input = { id = 1 }
err = "invalid"

[[example]]
name = "an amount is a number"
input = { id = 1, amount = "lots", urgent = true }
err = "invalid"

[[example]]
name = "an id is a number"
input = { id = "one", amount = 5 }
err = "invalid"

[[example]]
name = "a note is text"
input = { id = 1, amount = 5, note = 7 }
err = "invalid"

[[example]]
name = "urgent is true or false"
input = { id = 1, amount = 5, urgent = "very" }
err = "invalid"

[[example]]
name = "a day is a date"
input = { id = 1, amount = 5, day = 20260101 }
err = "invalid"

[[example]]
name = "a number in quotes reaches the rules"
input = { id = 1, amount = 5, note = true }
err = "invalid"
"####,
    );
    write(
        &dir,
        "scripts/session/whoami/body.rs",
        r####"pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let _ = input;
    let Some(actor) = &cx.actor else { return Err(Error::Unauthorized) };
    if actor.role != "user" {
        return Err(Error::Forbidden);
    }
    Ok(Output { id: actor.id })
}
"####,
    );
    write(
        &dir,
        "scripts/session/whoami/spec.toml",
        r####"kind = "action"
route = "POST /whoami"
actor = "public"

[output]
id = "int"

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
"####,
    );
    // An input left out, and one given as another type, for every type an input can have:
    // the script's parser answers, and the interpreter reads the request as it does.
    let (ok, out) = kumi(&dir, &["test", "--fresh"]);
    assert!(ok && out.contains("14 tests passed"), "{out}");
    assert!(!out.contains("E901") && out.contains("kumi test: preliminary: 14 examples and property tests of 2 scripts behaved"), "{out}");
    identical(&dir, 2, 140);

    // Rows that break an invariant before the script is called: both engines fail the example
    // there, in the runtime's words, and neither says the script broke it.
    let spec = dir.join("scripts/invoices/add_line/spec.toml");
    let old = std::fs::read_to_string(&spec).unwrap();
    let seeded = "\n[[example]]\nname = \"a second line\"\nseed = \"INSERT INTO users (id, name) VALUES (1, 'Ada'); INSERT INTO invoices (id, owner_id, total) VALUES (1, 1, 500); INSERT INTO lines (invoice_id, amount) VALUES (1, 200)\"\ninput = { id = 1, amount = 300, urgent = false }\nok = { total = 800 }\n";
    std::fs::write(&spec, format!("{old}{seeded}")).unwrap();
    let said = "scripts/invoices/add_line/spec.toml, example `a second line`: the example's seed breaks an invariant before the script runs: an invoice total equals the sum of its lines";
    let rows = "id = 1, owner_id = 1, status = 'draft', total = 500";
    let fix = "fix: the script has not been called yet.";
    let (ok, quick) = kumi(&dir, &["test", "--quick"]);
    assert!(!ok && quick.contains("`invoices/add_line::tests::example_10_a_second_line` did not behave as the spec says, in kumi's interpreter"), "{quick}");
    assert!(quick.contains(said) && quick.contains(rows) && quick.contains(fix) && !quick.contains("invariant broken"), "{quick}");
    let (ok, out) = kumi(&dir, &["test"]);
    assert!(!ok && !out.contains("E901"), "{out}");
    // Once from the interpreter, as preliminary, and in the last lines of the compiled run. The
    // compiled test's own report is the same word for word, or it would be printed whole too.
    assert!(out.matches(said).count() == 2 && out.matches(rows).count() == 1 && out.matches(fix).count() == 1, "{out}");
    assert!(out.contains("  add_line::tests::example_10_a_second_line: ") && !out.contains(" stdout ----") && !out.contains("invariant broken"), "{out}");
    // The example stops before its call in both engines, so their calls are still the same.
    identical(&dir, 2, 140);
    let _ = std::fs::remove_dir_all(dir);
}

/// The capabilities above the core. A script with `password` runs in both engines: the
/// interpreter calls the runtime's own hashing at a test's cost, with the call's seed, so even
/// the stored hash is the same text. `limit` is known and does nothing in a test. A script that sends
/// requests to other servers gets its example's answers in both, and what it sent and stored is the
/// same.
#[test]
fn both_engines_hash_passwords_and_answer_requests_alike() {
    let dir = tmp("engines-capabilities");
    write(
        &dir,
        "kumi.toml",
        r####"name = "caps"
"####,
    );
    write(
        &dir,
        "schema.sql",
        r####"CREATE TABLE orders (id INTEGER PRIMARY KEY, owner_id INTEGER NOT NULL, amount INTEGER NOT NULL, charge TEXT NOT NULL);
CREATE TABLE users (id INTEGER PRIMARY KEY, email TEXT NOT NULL UNIQUE, password_hash TEXT NOT NULL);
"####,
    );
    write(
        &dir,
        "scripts/acct/login/body.rs",
        r####"pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let Some(user) = cx.db.user_by_email(&input.email)? else {
        let _ = cx.password.verify_absent(&input.password);
        return Err(Error::WrongLogin);
    };
    if !cx.password.verify(&input.password, &user.password_hash) {
        return Err(Error::WrongLogin);
    }
    cx.session.sign_in(user.id, "user");
    Ok(Output { user_id: user.id })
}
"####,
    );
    write(
        &dir,
        "scripts/acct/login/spec.toml",
        r####"kind = "action"
route = "POST /login"
actor = "public"
limit = "60/minute per address"

[input]
email = { type = "text", max = 200 }
password = { type = "text", max = 200, secret = true }

[output]
user_id = "int"

[errors]
wrong_login = 422

[effects]
read = ["users"]
session = true
password = true

[query.user_by_email]
sql = "SELECT id, password_hash FROM users WHERE email = :email"
args = { email = "text" }
returns = "one?"

[[example]]
name = "an unknown address is a wrong login"
input = { email = "nobody@example.com", password = "correct horse" }
err = "wrong_login"
session = "unchanged"

[[example]]
name = "a stored value that is no hash is a wrong login"
seed = "INSERT INTO users (id, email, password_hash) VALUES (1, 'ada@example.com', 'correct horse')"
input = { email = "ada@example.com", password = "correct horse" }
err = "wrong_login"
"####,
    );
    write(
        &dir,
        "scripts/acct/signup/body.rs",
        r####"pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    // Hash before the first query: the transaction opens at the first query.
    let hash = cx.password.hash(&input.password);
    let second = cx.password.hash(&input.password);
    let again = cx.password.verify(&input.password, &hash) && cx.password.verify(&input.password, &second) && hash != second;
    let other = cx.password.verify(&format!("{} ", input.password), &hash);
    let absent = cx.password.verify_absent(&input.password);
    let old = cx.password.outdated(&hash);
    let plain_old = cx.password.outdated(&input.password);
    if cx.db.user_by_email(&input.email)?.is_some() {
        return Err(Error::EmailTaken);
    }
    let user_id = cx.db.insert_user(&input.email, &hash)?;
    cx.session.sign_in(user_id, "user");
    Ok(Output { user_id, hash, again, other, absent, old, plain_old })
}
"####,
    );
    write(
        &dir,
        "scripts/acct/signup/spec.toml",
        r####"kind = "action"
route = "POST /signup"
actor = "public"
limit = "10/minute per address"

[input]
email = { type = "text", min = 3, max = 200, trim = true }
password = { type = "text", min = 8, max = 200, secret = true }

[output]
user_id = "int"
hash = "text"
again = "bool"
other = "bool"
absent = "bool"
old = "bool"
plain_old = "bool"

[errors]
email_taken = 409

[effects]
write = ["users"]
session = true
password = true

[query.user_by_email]
sql = "SELECT id FROM users WHERE email = :email"
args = { email = "text" }
returns = "one?"

[query.insert_user]
sql = "INSERT INTO users (email, password_hash) VALUES (:email, :password_hash)"
args = { email = "text", password_hash = "text" }
returns = "id"

[[example]]
name = "signs up"
input = { email = "ada@example.com", password = "correct horse" }
ok = { user_id = 1, again = true, other = false, absent = false, old = false, plain_old = true }
session = "signed_in"
db = [{ sql = "SELECT COUNT(*) FROM users WHERE password_hash LIKE '%correct horse%'", is = 0 }]

[[example]]
name = "an address is used once"
seed = "INSERT INTO users (id, email, password_hash) VALUES (1, 'ada@example.com', 'x')"
input = { email = " ada@example.com ", password = "correct horse" }
err = "email_taken"
session = "unchanged"

[[example]]
name = "a short password is refused"
input = { email = "ada@example.com", password = "short" }
err = "invalid"
"####,
    );
    write(
        &dir,
        "scripts/shop/pay/body.rs",
        r####"pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    // A query that only reads may come before a request the script waits for.
    let n = cx.db.count(cx.actor.id)?;
    let base = format!("http://127.0.0.1:{}", input.port);
    let answer = cx.http.post_form(&format!("{base}/charge"), &[("amount", &input.amount.to_string()), ("n", &n.to_string())]);
    if answer.status == 0 {
        return Err(Error::Unavailable);
    }
    let Some(charge) = answer.text("id").filter(|_| answer.ok()) else { return Err(Error::Declined) };
    let order = cx.db.insert(cx.actor.id, input.amount, &charge)?;
    cx.http.post_json_later(&format!("{base}/{}", input.path), &format!("{{\"order\":{order},\"charge\":{}}}", json_text(&charge)));
    Ok(Output { order, charge })
}
"####,
    );
    write(
        &dir,
        "scripts/shop/pay/spec.toml",
        r####"kind = "action"
route = "POST /pay"
actor = "user"

[input]
amount = { type = "int", min = 1, max = 100000 }
port = { type = "int", min = 1, max = 65535 }
path = { type = "text", one_of = ["hook", "gone"] }

[output]
order = "int"
charge = "text"

[errors]
declined = 402
unavailable = 424

[effects]
write = ["orders"]
http = [{ host = "127.0.0.1", secret = "SINK_KEY", answer = { status = 200, body = '{"id":"ch_default"}' } }]

[query.count]
sql = "SELECT COUNT(*) FROM orders WHERE owner_id = :owner_id"
args = { owner_id = "int" }
returns = "scalar:int"
allow_scan = true

[query.insert]
sql = "INSERT INTO orders (owner_id, amount, charge) VALUES (:owner_id, :amount, :charge)"
args = { owner_id = "int", amount = "int", charge = "text" }
returns = "id"

[[example]]
name = "charges, stores the order and tells the hook"
input = { amount = 500, port = 9, path = "hook" }
http = [{ status = 200, body = '{"id":"ch_1"}' }]
ok = { order = 1, charge = "ch_1" }
http_sent = 2
http_contains = ["POST http://127.0.0.1:9/charge", "amount=500&n=0", "POST http://127.0.0.1:9/hook", '{"order":1,"charge":"ch_1"}']
db = [{ sql = "SELECT charge FROM orders WHERE id = 1", is = "ch_1" }]

[[example]]
name = "a refused charge stores nothing"
input = { amount = 500, port = 9, path = "hook" }
http = [{ status = 402, body = '{"error":"card_declined"}' }]
err = "declined"
db = [{ sql = "SELECT COUNT(*) FROM orders", is = 0 }]

[[example]]
name = "no answer stores nothing"
input = { amount = 500, port = 9, path = "hook" }
http = [{ status = 0 }]
err = "unavailable"
db = [{ sql = "SELECT COUNT(*) FROM orders", is = 0 }]

[[example]]
name = "an example that gives no answer gets the one the host declares"
input = { amount = 7, port = 9, path = "gone" }
ok = { charge = "ch_default" }
http_sent = 2
"####,
    );
    let (ok, out) = kumi(&dir, &["test", "--fresh"]);
    // (No word here on the interpreter's early look: hashing takes it about as long as the
    // compiled tests take, and `kumi test` does not wait for it.)
    assert!(ok && out.contains("12 tests passed") && !out.contains("E901"), "{out}");
    identical(&dir, 3, 201);
    let (ok, out) = kumi(&dir, &["test", "--quick"]);
    assert!(
        ok && out.contains("12 examples and property tests of 3 scripts behaved as the spec says in kumi's interpreter") && !out.contains("not run"),
        "{out}"
    );
    let _ = std::fs::remove_dir_all(dir);
}
