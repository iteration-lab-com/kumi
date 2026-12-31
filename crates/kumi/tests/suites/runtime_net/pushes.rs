//! What an example can say about live pages (`pushes`), which live pages share one render
//! between callers, and an example that expects a failed statement. A throwaway app: notes in
//! lists, a live page per list that reads the caller, a live page that shows everyone the same.
use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::Duration;

fn kumi(dir: &Path, args: &[&str]) -> (bool, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_kumi")).args(args).arg("--dir").arg(dir).output().expect("run kumi");
    (out.status.success(), format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr)))
}

const PAGE: &str = r#"kind = "page"
route = "GET ROUTE"
actor = "user"
title = "Notes"
watch = [WATCH]

[input]
list = { type = "int", min = 1 }

[output]
notes = "rows:notes"

[effects]
read = ["notes"]

[query.notes]
sql = "SELECT id, body FROM notes WHERE list_id = :list AND (owner_id = :owner OR :owner = 0) ORDER BY id"
args = { list = "int", owner = "int" }
returns = "many"

[[example]]
name = "lists"
input = { list = 1 }
ok = { notes = 0 }
"#;

const ADD: &str = r#"kind = "action"
route = "POST /lists/:list/notes"
actor = "user"

[input]
list = { type = "int", min = 1 }
body = { type = "text", min = 1, max = 200, trim = true }

[output]
id = "int"

[effects]
write = ["notes"]

[query.insert_note]
sql = "INSERT INTO notes (list_id, owner_id, body) VALUES (:list, :owner, :body)"
args = { list = "int", owner = "int", body = "text" }
returns = "id"

[[example]]
name = "a note reaches its list and its owner, and nobody else"
seed = "INSERT INTO users (id, name) VALUES (7, 'Ada'), (8, 'Grace');"
actor = { id = 7 }
input = { list = 1, body = "first" }
ok = { id = 1 }
db = [{ sql = "SELECT id FROM notes WHERE list_id = 1", rows = 1 }]
pushes = PUSHES

[[example]]
name = "a note without a body never gets past the parser and pushes nothing"
actor = { id = 7 }
input = { list = 1 }
err = "invalid"
db = [{ sql = "SELECT id FROM notes", rows = 0 }]
pushes = []

[[example]]
name = "a refused note pushes nothing"
seed = "INSERT INTO users (id, name) VALUES (7, 'Ada');"
actor = { id = 7 }
input = { list = 1, body = "   " }
err = "invalid"
pushes = []

[[example]]
name = "a note that cannot be stored is an internal error and pushes nothing"
seed = """
INSERT INTO users (id, name) VALUES (7, 'Ada');
CREATE TRIGGER full BEFORE INSERT ON notes BEGIN SELECT RAISE(ABORT, 'the list is full'); END;
"""
actor = { id = 7 }
input = { list = 1, body = "one too many" }
err = "internal"
db = [{ sql = "SELECT COUNT(*) FROM notes", is = 0 }]
pushes = []
"#;

const RIGHT: &str = r#"[
  { page = "notes/list", input = { list = 1 }, actor = { id = 7 } },
  { page = "notes/list", input = { list = 1 }, actor = { id = 8 } },
  { page = "notes/list", input = { list = 2 }, actor = { id = 7 } },
  { page = "notes/list", input = { list = 2 }, actor = { id = 8 }, not = true },
  { page = "notes/wall", input = { list = 1 } },
  { page = "notes/wall", input = { list = 2 }, not = true },
]"#;

/// `list_body` is the body of the page that reads the caller; `pushes` the value of the key
/// in the first example of the action.
fn app(name: &str, wall_body: &str, pushes: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("kumi-pushes-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let write = |path: &str, text: &str| {
        let path = dir.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    };
    write("kumi.toml", "name = \"pushes\"\n");
    write(
        "schema.sql",
        "CREATE TABLE users (id INTEGER PRIMARY KEY, name TEXT NOT NULL);\n\
         CREATE TABLE notes (id INTEGER PRIMARY KEY, list_id INTEGER NOT NULL, owner_id INTEGER NOT NULL, body TEXT NOT NULL);\n\
         CREATE INDEX notes_list ON notes (list_id, id);\nCREATE INDEX notes_owner ON notes (owner_id);\n",
    );
    // Per caller: it watches a list, and everything of its own caller.
    write(
        "scripts/notes/list/spec.toml",
        &PAGE.replace("ROUTE", "/lists/:list").replace("WATCH", r#""notes.list_id = input.list", "notes.owner_id = actor.id""#),
    );
    write(
        "scripts/notes/list/body.rs",
        "pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {\n    Ok(Output { notes: cx.db.notes(input.list, cx.actor.id)? })\n}\n",
    );
    write("scripts/notes/list/view.html", "<main data-live>{% for note in notes %}<p>{{ note.body }}</p>{% end %}</main>\n");
    // The same for everyone.
    write("scripts/notes/wall/spec.toml", &PAGE.replace("ROUTE", "/walls/:list").replace("WATCH", r#""notes.list_id = input.list""#));
    write("scripts/notes/wall/body.rs", wall_body);
    write("scripts/notes/wall/view.html", "<main data-live>{% for note in notes %}<p>{{ note.body }}</p>{% end %}</main>\n");
    // Not live.
    write("scripts/notes/plain/spec.toml", &PAGE.replace("ROUTE", "/plain/:list").replace("watch = [WATCH]\n", ""));
    write("scripts/notes/plain/body.rs", wall_body);
    write("scripts/notes/plain/view.html", "<main>{% for note in notes %}<p>{{ note.body }}</p>{% end %}</main>\n");
    write("scripts/notes/add/spec.toml", &ADD.replace("PUSHES", pushes));
    write(
        "scripts/notes/add/body.rs",
        "pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {\n    Ok(Output { id: cx.db.insert_note(input.list, cx.actor.id, &input.body)? })\n}\n",
    );
    dir
}

const WALL: &str = "pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {\n    Ok(Output { notes: cx.db.notes(input.list, 0)? })\n}\n";

#[test]
fn an_example_says_which_open_pages_a_call_pushes_and_which_it_leaves_alone() {
    let dir = app("right", WALL, RIGHT);
    let (ok, out) = kumi(&dir, &["test"]);
    assert!(ok && out.contains("11 tests passed"), "{out}");

    // Each of the entries turned around fails, and says what the page watches and what the call changed.
    for (entry, turned, says) in [
        (
            r#"{ page = "notes/list", input = { list = 2 }, actor = { id = 8 }, not = true }"#,
            r#"{ page = "notes/list", input = { list = 2 }, actor = { id = 8 } }"#,
            r#"expects the call to push the live page notes/list with list = 2, and it does not: that page watches ["notes.list_id=2", "notes.owner_id=8"]; the call changed ["notes", "notes.list_id=1", "notes.owner_id=7"]"#,
        ),
        (
            r#"{ page = "notes/wall", input = { list = 1 } }"#,
            r#"{ page = "notes/wall", input = { list = 1 }, not = true }"#,
            r#"expects the call to leave the live page notes/wall with list = 1 alone, but it pushes it: the page watches ["notes.list_id=1"], which the call changed"#,
        ),
        (
            r#"{ page = "notes/list", input = { list = 2 }, actor = { id = 7 } }"#,
            r#"{ page = "notes/list", input = { list = 2 }, actor = { id = 7 }, not = true }"#,
            r#"alone, but it pushes it: the page watches ["notes.owner_id=7"]"#,
        ),
    ] {
        assert!(RIGHT.contains(entry));
        let dir = app("turned", WALL, &RIGHT.replace(entry, turned));
        let (ok, out) = kumi(&dir, &["test"]);
        assert!(!ok && out.contains(says), "{turned}: {out}");
        let _ = std::fs::remove_dir_all(&dir);
    }
    // "Pushes nothing" fails for a call that changes something a page watches.
    let dir2 = app("nothing", WALL, "[]");
    let (ok, out) = kumi(&dir2, &["test"]);
    assert!(!ok && out.contains("what the call pushes to live pages"), "{out}");
    let _ = std::fs::remove_dir_all(&dir2);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn an_entry_that_names_no_open_page_is_a_problem_of_the_example() {
    for (pushes, problem, fix) in [
        (r#"[{ page = "notes/nope", input = { list = 1 } }]"#, "pushes names `notes/nope`, which is not a live page", "this app has: notes/list, notes/wall"),
        (
            r#"[{ page = "notes/plain", input = { list = 1 } }]"#,
            "pushes names `notes/plain`, which is not a live page",
            "a live page is a page with a `watch` line",
        ),
        (r#"[{ page = "notes/wall", input = { lst = 1 } }]"#, "pushes: `lst` is not an input field of notes/wall", "its input fields: list"),
        (r#"[{ page = "notes/wall", input = { list = "one" } }]"#, "pushes: input `list` of notes/wall has another type", ""),
        (
            r#"[{ page = "notes/wall" }]"#,
            "pushes: notes/wall watches by its input `list`, which the entry does not give",
            r#"pushes = [{ page = "notes/wall", input = { list = ... } }]"#,
        ),
        (r#"["notes/wall"]"#, "each entry of `pushes` names a live page", r#"pushes = [{ page = "boards/show", input = { id = 1 } }"#),
        (r#"[{ page = "notes/wall", input = { list = 1 }, never = true }]"#, "never", ""),
        (r#""notes/wall""#, "`pushes` must be a list", "pushes = [] says the call pushes nothing"),
    ] {
        let dir = app("wrong", WALL, pushes);
        let (ok, out) = kumi(&dir, &["check"]);
        assert!(!ok && out.contains("error[E") && out.contains("scripts/notes/add/spec.toml") && out.contains(problem) && out.contains(fix), "{pushes}: {out}");
        // One problem, said once.
        assert_eq!(out.matches(problem).count(), 1, "{pushes}: {out}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[test]
fn a_live_page_is_shared_between_callers_exactly_when_its_body_never_names_the_actor() {
    let shared = "one render serves every watcher with the same role and input";
    let per_caller = "rendered once per caller";
    let dir = app("shared", WALL, RIGHT);
    let (ok, out) = kumi(&dir, &["show", "notes/wall"]);
    assert!(ok && out.contains(shared) && !out.contains(per_caller), "{out}");
    // The page that reads the caller, and the page that watches by the caller's id.
    let (ok, out) = kumi(&dir, &["show", "notes/list"]);
    assert!(ok && out.contains(per_caller) && !out.contains(shared), "{out}");
    // A page that is not live says neither.
    let (_, out) = kumi(&dir, &["show", "notes/plain"]);
    assert!(!out.contains(shared) && !out.contains(per_caller), "{out}");
    // The generated routing table carries the decision.
    let (ok, out) = kumi(&dir, &["build"]);
    assert!(ok, "{out}");
    let main = std::fs::read_to_string(dir.join(".kumi/gen/main.rs")).unwrap();
    let route = |script: &str| main.lines().find(|l| l.contains(&format!("script: \"{script}\""))).unwrap_or_else(|| panic!("{script}: {main}")).to_string();
    assert!(route("notes/wall").ends_with("live: Some(shard_notes::wall::topics), shared: !shard_notes::wall::SHOWS_ACTOR },"), "{}", route("notes/wall"));
    assert!(route("notes/list").ends_with("live: Some(shard_notes::list::topics), shared: false },"), "{}", route("notes/list"));
    assert!(route("notes/plain").ends_with("live: None, shared: false },"), "{}", route("notes/plain"));
    let _ = std::fs::remove_dir_all(&dir);

    // Any way of naming the actor makes the page per caller: a field, a pattern, a comment.
    // A word that only contains it does not.
    for (body, want) in [
        (
            "pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {\n    let me = cx.actor.id * 0;\n    Ok(Output { notes: cx.db.notes(input.list, me)? })\n}\n",
            per_caller,
        ),
        (
            "pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {\n    let Cx { db, actor, .. } = cx;\n    Ok(Output { notes: db.notes(input.list, actor.id * 0)? })\n}\n",
            per_caller,
        ),
        (
            "pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {\n    // the actor does not matter here\n    Ok(Output { notes: cx.db.notes(input.list, 0)? })\n}\n",
            per_caller,
        ),
        (
            "pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {\n    let factor = 0;\n    let actors_seen = factor;\n    Ok(Output { notes: cx.db.notes(input.list, actors_seen)? })\n}\n",
            shared,
        ),
    ] {
        let dir = app("body", body, RIGHT);
        let (ok, out) = kumi(&dir, &["show", "notes/wall"]);
        assert!(ok && out.contains(want), "{body}: {out}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}

// ---------------------------------------------------------------- a layout that shows the caller

/// The throwaway app with a layout around the page that everyone shares. `header` is what
/// the layout puts above the page.
fn app_with_layout(name: &str, header: &str) -> PathBuf {
    let dir = app(name, WALL, RIGHT);
    std::fs::create_dir_all(dir.join("layouts")).unwrap();
    std::fs::create_dir_all(dir.join("partials")).unwrap();
    std::fs::write(dir.join("layouts/main.html"), format!("<!doctype html>\n<html><body>\n<header>{header}</header>\n{{{{ content }}}}\n</body></html>\n"))
        .unwrap();
    std::fs::write(dir.join("partials/who.html"), "<b>{% if who %}signed in as {{ who.id }}{% end %}</b>\n").unwrap();
    let spec = dir.join("scripts/notes/wall/spec.toml");
    let text = std::fs::read_to_string(&spec).unwrap();
    std::fs::write(&spec, text.replace("title = \"Notes\"\n", "title = \"Notes\"\nlayout = \"main\"\n")).unwrap();
    dir
}

struct Served {
    child: Child,
    addr: String,
    dir: PathBuf,
}

impl Drop for Served {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// Build the app and serve it on a port the system picks.
fn serve(dir: PathBuf) -> Served {
    let (ok, out) = kumi(&dir, &["build"]);
    assert!(ok, "{out}");
    // The line that names the binary, wherever it stands: a machine's first build says more after it.
    let binary = out.lines().rev().find(|l| l.contains(".kumi")).unwrap_or_else(|| panic!("no binary named in:\n{out}")).to_string();
    let mut child = Command::new(binary)
        .env("KUMI_DEV", "1")
        .env("KUMI_ADDR", "127.0.0.1:0")
        .env("KUMI_DB", dir.join("served.db"))
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("start the app");
    let mut out = std::io::BufReader::new(child.stdout.take().unwrap());
    // From here on the server is stopped and its folder removed, also when a check below fails.
    let mut served = Served { child, addr: String::new(), dir };
    let mut line = String::new();
    std::io::BufRead::read_line(&mut out, &mut line).unwrap();
    assert!(line.contains("listening on http://"), "the app did not start: {line:?}");
    served.addr = line.trim().rsplit("http://").next().unwrap().to_string();
    // Keeps reading so the app can keep writing to its stdout.
    std::thread::spawn(move || {
        let mut sink = String::new();
        while std::io::BufRead::read_line(&mut out, &mut sink).is_ok_and(|n| n > 0) {
            sink.clear();
        }
    });
    served
}

impl Served {
    /// One request on its own connection: the status and the body.
    fn request(&self, method: &str, target: &str, headers: &str, body: &str) -> (u16, String) {
        let mut c = TcpStream::connect(&self.addr).unwrap();
        c.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
        c.write_all(
            format!("{method} {target} HTTP/1.1\r\nhost: localhost\r\nconnection: close\r\ncontent-length: {}\r\n{headers}\r\n{body}", body.len()).as_bytes(),
        )
        .unwrap();
        let mut all = String::new();
        let _ = c.read_to_string(&mut all);
        let status = all.split(' ').nth(1).and_then(|s| s.parse().ok()).unwrap_or(0);
        (status, all.split_once("\r\n\r\n").map(|(_, b)| b.to_string()).unwrap_or_default())
    }
    /// The page as a stream for one caller, read up to the line that says it is open.
    fn watch(&self, target: &str, actor: &str) -> TcpStream {
        let mut c = TcpStream::connect(&self.addr).unwrap();
        c.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
        c.write_all(format!("GET {target} HTTP/1.1\r\nhost: localhost\r\naccept: text/event-stream\r\nx-kumi-actor: {actor}\r\n\r\n").as_bytes()).unwrap();
        let head = read_until(&mut c, ": open\n\n");
        assert!(head.starts_with("HTTP/1.1 200 OK") && head.ends_with(": open\n\n"), "{head}");
        c
    }
    fn add(&self, body: &str) {
        let (status, out) = self.request(
            "POST",
            "/lists/1/notes",
            "x-kumi-actor: 9:user\r\ncontent-type: application/json\r\naccept: application/json\r\n",
            &format!("{{\"body\":{body:?}}}"),
        );
        assert_eq!(status, 200, "{out}");
    }
}

fn read_until(c: &mut TcpStream, end: &str) -> String {
    let mut all = Vec::new();
    let mut byte = [0u8; 1];
    while !all.ends_with(end.as_bytes()) {
        match c.read(&mut byte) {
            Ok(1) => all.push(byte[0]),
            _ => break,
        }
    }
    String::from_utf8_lossy(&all).into_owned()
}

/// The next event of a stream: its name and its data, the `data:` lines joined.
fn event(c: &mut TcpStream) -> (String, String) {
    let text = read_until(c, "\n\n");
    let mut lines = text.trim_end_matches('\n').split('\n');
    let name = lines.next().and_then(|l| l.strip_prefix("event: ")).unwrap_or_else(|| panic!("{text:?}")).to_string();
    let data: Vec<&str> = lines.map(|l| l.strip_prefix("data: ").unwrap_or_else(|| panic!("{text:?}"))).collect();
    (name, data.join("\n"))
}

/// What the page's script does with the data of a `patch` event (ASCII pages only here).
fn apply(page: &str, data: &str) -> String {
    let (mut out, mut kept, mut x) = (String::new(), 0, 0);
    while x < data.len() {
        let y = x + data[x..].find('\n').unwrap();
        let n: Vec<usize> = data[x..y].split(' ').map(|n| n.parse().unwrap()).collect();
        out.push_str(&page[kept..n[0]]);
        out.push_str(&data[y + 1..y + 1 + n[2]]);
        kept = n[0] + n[1];
        x = y + n[2] + 2;
    }
    out + &page[kept..]
}

#[test]
fn a_page_whose_layout_shows_the_caller_is_never_shared_between_callers() {
    // Decided when the app is generated: the layout itself, a partial it includes, or neither.
    for (name, header, per_caller) in [
        ("layout-actor", "{% if actor %}signed in as {{ actor.id }} ({{ actor.role }}){% else %}nobody{% end %}", true),
        ("layout-partial", "{% include \"who.html\" with actor %}", true),
        ("layout-plain", "everyone sees this", false),
    ] {
        let dir = app_with_layout(name, header);
        let (ok, out) = kumi(&dir, &["show", "notes/wall"]);
        assert!(ok && out.contains(if per_caller { "rendered once per caller" } else { "one render serves every watcher" }), "{name}: {out}");
        let (ok, out) = kumi(&dir, &["build"]);
        assert!(ok, "{name}: {out}");
        let main = std::fs::read_to_string(dir.join(".kumi/gen/main.rs")).unwrap();
        let route = main.lines().find(|l| l.contains("script: \"notes/wall\"")).unwrap();
        assert!(route.ends_with(if per_caller { "shared: false }," } else { "shared: !shard_notes::wall::SHOWS_ACTOR }," }), "{name}: {route}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    // And as served: two callers of the same role watch the same page with the same input.
    let s = serve(app_with_layout("layout-served", "{% if actor %}signed in as {{ actor.id }} ({{ actor.role }}){% end %}"));
    let page = |actor: &str| s.request("GET", "/walls/1", &format!("x-kumi-actor: {actor}\r\naccept: text/html\r\n"), "").1;
    let mut streams = [s.watch("/walls/1", "7:user"), s.watch("/walls/1?x=1", "8:user")];
    let who = ["signed in as 7 (user)", "signed in as 8 (user)"];
    s.add("first");
    let mut pages = Vec::new();
    for i in 0..2 {
        let (name, data) = event(&mut streams[i]);
        assert_eq!(name, "html");
        assert!(data.contains(who[i]) && !data.contains(who[1 - i]) && data.contains("<p>first</p>"), "{data}");
        pages.push(data);
    }
    // Later pushes are patches against each caller's own page, and carry nobody's header.
    for note in ["second", "third"] {
        s.add(note);
        for i in 0..2 {
            let (name, data) = event(&mut streams[i]);
            assert_eq!(name, "patch");
            assert!(!data.contains("signed in as") && data.contains(note), "{data}");
            pages[i] = apply(&pages[i], &data);
            assert!(pages[i].contains(who[i]) && !pages[i].contains(who[1 - i]) && pages[i].contains(&format!("<p>{note}</p>")), "{}", pages[i]);
        }
    }
    // What each caller holds after the patches is what a load of the page gives that caller.
    assert_eq!(pages[0], page("7:user"));
    assert_eq!(pages[1], page("8:user"));
    assert_ne!(pages[0], pages[1]);
}

/// The wall with a title made from its data: how many pages of three notes it holds.
fn app_with_a_title_from_the_data(name: &str) -> PathBuf {
    const PAGED: &str = "pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {\n    let notes = cx.db.notes(input.list, 0)?;\n    let mut pages = 0;\n    for (i, _) in notes.iter().enumerate() {\n        if i % 3 == 0 {\n            pages += 1;\n        }\n    }\n    Ok(Output { notes, pages })\n}\n";
    let dir = app(name, WALL, RIGHT);
    std::fs::write(dir.join("scripts/notes/wall/body.rs"), PAGED).unwrap();
    std::fs::create_dir_all(dir.join("layouts")).unwrap();
    std::fs::write(dir.join("layouts/main.html"), "<!doctype html>\n<html><head><title>{{ title }}</title></head><body>\n{{ content }}\n</body></html>\n")
        .unwrap();
    let spec = dir.join("scripts/notes/wall/spec.toml");
    let text = std::fs::read_to_string(&spec).unwrap();
    let text = text
        .replace("title = \"Notes\"\n", "title = \"Wall {{ pages }}\"\nlayout = \"main\"\n")
        .replace("notes = \"rows:notes\"\n", "notes = \"rows:notes\"\npages = \"int\"\n")
        .replace("ok = { notes = 0 }", "ok = { notes = 0, pages = 0 }");
    assert!(text.contains("Wall {{ pages }}") && text.contains("pages = \"int\"") && text.contains("pages = 0"), "{text}");
    std::fs::write(&spec, text).unwrap();
    dir
}

#[test]
fn a_push_carries_the_title_when_the_title_changed_and_only_then() {
    let s = serve(app_with_a_title_from_the_data("title"));
    let load = || s.request("GET", "/walls/1", "x-kumi-actor: 7:user\r\naccept: text/html\r\n", "").1;
    assert!(load().contains("<title>Wall 0</title>"), "{}", load());
    let mut stream = s.watch("/walls/1", "7:user");
    // The first push is the whole document, title and all.
    s.add("one");
    let (name, mut page) = event(&mut stream);
    assert!(name == "html" && page.contains("<title>Wall 1</title>") && page.contains("<p>one</p>"), "{name}: {page}");
    // Two more notes are on the same page of three: the title is as it was, and the
    // patches say nothing of it.
    for note in ["two", "three"] {
        s.add(note);
        let (name, data) = event(&mut stream);
        assert!(name == "patch" && data.contains(note) && !data.contains("Wall") && !data.contains("title"), "{name}: {data}");
        page = apply(&page, &data);
        assert!(page.contains("<title>Wall 1</title>"), "{page}");
    }
    // The fourth begins a second page: this patch carries the new title, and the document
    // the client holds has it, which is what the page's script sets the tab's title from.
    s.add("four");
    let (name, data) = event(&mut stream);
    assert!(name == "patch" && data.contains("four") && data.contains('2'), "{name}: {data}");
    assert!(data.len() < page.len() / 2 && !data.contains("three"), "the title and the new note, and nothing of what lies between: {data}");
    page = apply(&page, &data);
    assert!(page.contains("<title>Wall 2</title>") && page.contains("<p>four</p>"), "{page}");
    assert_eq!(page, load(), "what the stream holds is what a load of the page gives");
    // A stream opened now gets the title with its first page.
    let mut late = s.watch("/walls/1", "8:user");
    s.add("five");
    let (name, data) = event(&mut late);
    assert!(name == "html" && data.contains("<title>Wall 2</title>"), "{name}: {data}");
    let (name, data) = event(&mut stream);
    assert!(name == "patch" && !data.contains("Wall"), "{name}: {data}");
}
