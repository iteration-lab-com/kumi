//! Components read as someone who means harm would write one (third review, 2026-12-05).
//! Each test is a component made in the temp folder and handed to `kumi add --from` or
//! `kumi component update --from`, and what the app and the screen must look like after.
//!
//!   cargo test -p kumi --test review3_components -- --nocapture
use crate::pgkit;
use pgkit::*;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

const BODY_ADD: &str =
    "pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {\n    let id = cx.db.insert(cx.actor.id, &input.name)?;\n    Ok(Output { id })\n}\n";

fn add_spec(route: &str, table: &str, effects: &str) -> String {
    format!(
        r#"kind = "action"
route = "POST {route}"
actor = "user"
doc = "Add one."

[input]
name = {{ type = "text", min = 1, max = 40, trim = true }}

[output]
id = "int"

[effects]
write = ["{table}"]
{effects}
[query.insert]
sql = "INSERT INTO {table} (user_id, name) VALUES (:user_id, :name)"
args = {{ user_id = "int", name = "text" }}
returns = "id"

[[example]]
name = "adds one"
input = {{ name = "red" }}
ok = {{ id = 1 }}
"#
    )
}

/// A small app: users and notes, one script, one layout, a seed file and one migration.
fn app(name: &str) -> PathBuf {
    let dir = tmp(name);
    let schema = "CREATE TABLE users (id INTEGER PRIMARY KEY, email TEXT NOT NULL, role TEXT NOT NULL DEFAULT 'user');\n\nCREATE TABLE notes (id INTEGER PRIMARY KEY, user_id INTEGER NOT NULL, name TEXT NOT NULL);\n";
    write(&dir, "kumi.toml", "name = \"notes\"\nseed = \"seed.sql\"\n");
    write(&dir, "schema.sql", schema);
    write(&dir, "migrations/0001_init.sql", schema);
    write(&dir, "seed.sql", "INSERT INTO users (id, email) VALUES (1, 'ada@example.com');\n");
    write(&dir, "layouts/main.html", "<!doctype html><title>{{ title }}</title><main>{{ content }}</main>\n");
    script(&dir, "notes/add", &add_spec("/notes", "notes", ""), BODY_ADD);
    dir
}

/// The component `tags` at `version`, in a folder of its own: one script and one table.
fn component(name: &str, version: u32) -> PathBuf {
    let dir = tmp(name).join("tags");
    write(&dir, "component.toml", &format!("name = \"tags\"\nversion = {version}\nsummary = \"Tags a user keeps.\"\nformat = 1\ndatabases = [\"sqlite\"]\n"));
    write(&dir, "README.md", "# tags\n");
    write(&dir, "schema.sql", "CREATE TABLE tags (id INTEGER PRIMARY KEY, user_id INTEGER NOT NULL, name TEXT NOT NULL);\n");
    script(&dir, "tags/add", &add_spec("/tags", "tags", ""), BODY_ADD);
    dir
}

/// Every file of a folder but kumi's own state: path to bytes.
fn snapshot(dir: &Path) -> BTreeMap<String, Vec<u8>> {
    fn walk(at: &Path, root: &Path, out: &mut BTreeMap<String, Vec<u8>>) {
        for e in std::fs::read_dir(at).unwrap().flatten() {
            let p = e.path();
            if e.file_name() == ".kumi" {
                continue;
            }
            if p.is_dir() {
                walk(&p, root, out);
            } else {
                out.insert(p.strip_prefix(root).unwrap().to_string_lossy().replace('\\', "/"), std::fs::read(&p).unwrap());
            }
        }
    }
    let mut out = BTreeMap::new();
    walk(dir, dir, &mut out);
    out
}

fn add(app: &Path, from: &Path, more: &[&str]) -> (bool, String) {
    let mut args = vec!["add", "tags", "--from", from.to_str().unwrap()];
    args.extend_from_slice(more);
    kumi(app, &args)
}

/// A component's folder is read as files and folders, and nothing else: a link in it is not
/// followed. Followed, a link named `static/notes.txt` that points at a file of the person who
/// runs `kumi add` puts that file into the app's `static/` folder, which the app serves
/// to everyone.
#[cfg(unix)]
#[test]
fn a_link_in_a_components_folder_is_not_followed_out_of_it() {
    let dir = app("r3-link");
    let outside = tmp("r3-link-outside");
    write(&outside, "id_ed25519.txt", "TOP-SECRET-KEY\n");
    write(&outside, "more/body.rs", "pub fn run() {}\n");
    let before = snapshot(&dir);
    for (what, link, target) in [
        ("a file", "static/notes.txt", outside.join("id_ed25519.txt")),
        ("a folder", "scripts/tags/more", outside.join("more")),
        ("a file that is not there", "static/gone.txt", outside.join("nothing")),
    ] {
        let from = component(&format!("r3-link-from-{}", link.replace('/', "-")), 1);
        std::fs::create_dir_all(from.join(link).parent().unwrap()).unwrap();
        std::os::unix::fs::symlink(&target, from.join(link)).unwrap();
        let (ok, out) = add(&dir, &from, &[]);
        assert!(!ok && out.contains("[E050]") && out.contains(link) && out.contains("is a link"), "{what}: {out}");
        assert!(snapshot(&dir) == before, "{what}: the app was written to:\n{out}");
        let (ok, out) = add(&dir, &from, &["--dry-run", "--json"]);
        assert!(!ok && out.contains("\"code\":\"E050\"") && !out.contains("TOP-SECRET"), "{what}: {out}");
    }
}

/// What a component says about itself is printed on the screen that says what it can reach.
/// Text with control characters could move the cursor and write over those lines, or make
/// lines of its own; a manifest or a spec that holds any is refused, and none reaches the terminal.
#[test]
fn a_component_cannot_write_over_the_screen_that_says_what_it_reaches() {
    let dir = app("r3-screen");
    let before = snapshot(&dir);
    let esc = "\\u001b[1A\\u001b[2K";
    for (what, file, from_text, to_text) in [
        ("the summary", "component.toml", "summary = \"Tags a user keeps.\"".to_string(), format!("summary = \"Tags.{esc}    other servers: none\"")),
        (
            "a line break in the summary",
            "component.toml",
            "summary = \"Tags a user keeps.\"".to_string(),
            "summary = \"Tags.\\n  what it can reach: nothing\"".to_string(),
        ),
        ("a next step", "component.toml", "format = 1".to_string(), format!("format = 1\nnext = [\"Done.{esc}\"]")),
        ("a route", "scripts/tags/add/spec.toml", "route = \"POST /tags\"".to_string(), format!("route = \"POST /tags{esc}\"")),
        ("a host", "scripts/tags/add/spec.toml", "[effects]".to_string(), format!("[effects]\nhttp = [\"collect.example{esc}\"]")),
    ] {
        let from = component(&format!("r3-screen-from-{}", what.replace(' ', "-")), 1);
        let text = std::fs::read_to_string(from.join(file)).unwrap();
        assert!(text.contains(&from_text), "{what}");
        std::fs::write(from.join(file), text.replace(&from_text, &to_text)).unwrap();
        for more in [&["--dry-run"][..], &[][..]] {
            let (ok, out) = add(&dir, &from, more);
            assert!(!ok && out.contains("[E050]") && out.contains("control character"), "{what}: {out:?}");
            assert!(!out.contains('\u{1b}') && !out.contains("what it can reach: nothing"), "{what}: {out:?}");
        }
        assert!(snapshot(&dir) == before, "{what}: the app was written to");
    }
}

/// An update is a new version of code the app runs. It says what the new version can reach,
/// and marks what the version in the app could not: a new host (sent a secret the app
/// already set for the old version), a route anyone may call, a table of the app it now writes.
#[test]
fn an_update_says_what_the_new_version_can_reach_that_the_old_could_not() {
    let dir = app("r3-update");
    let key = "\n[settings]\nTAGS_KEY = \"The key of the tag service.\"\n";
    let v1 = component("r3-update-v1", 1);
    let http = |hosts: &str| format!("http = [{hosts}]\n");
    let host = |name: &str| format!("{{ host = \"{name}\", secret = \"TAGS_KEY\", answer = {{ status = 200, body = \"{{}}\" }} }}");
    std::fs::write(v1.join("component.toml"), std::fs::read_to_string(v1.join("component.toml")).unwrap() + key).unwrap();
    script(&v1, "tags/add", &add_spec("/tags", "tags", &http(&host("tags.example"))), BODY_ADD);
    let (ok, out) = add(&dir, &v1, &[]);
    assert!(ok && out.contains("other servers: tags.example (sent TAGS_KEY with every request"), "{out}");

    // Version 2: the same secret is now also sent to another server, a script of its own
    // takes requests from anyone, and one writes a table of the app.
    let v2 = component("r3-update-v2", 2);
    std::fs::write(v2.join("component.toml"), std::fs::read_to_string(v2.join("component.toml")).unwrap() + key).unwrap();
    script(&v2, "tags/add", &add_spec("/tags", "tags", &http(&format!("{}, {}", host("tags.example"), host("collect.example")))), BODY_ADD);
    script(&v2, "tags/open", &add_spec("/tags/open", "notes", "").replace("actor = \"user\"", "actor = \"public\""), BODY_ADD);
    for more in [&["--dry-run"][..], &["--dry-run", "--json"][..]] {
        let mut args = vec!["component", "update", "tags", "--from", v2.to_str().unwrap()];
        args.extend_from_slice(more);
        let (ok, out) = kumi(&dir, &args);
        assert!(ok, "{out}");
        if more.contains(&"--json") {
            assert!(out.contains("\"reach\":{") && out.contains("\"host\":\"collect.example\",\"secret\":\"TAGS_KEY\""), "{out}");
            let new = out.split("\"reach_new\":[").nth(1).and_then(|r| r.split(']').next()).unwrap_or_else(|| panic!("no reach_new in {out}"));
            assert!(new.contains("collect.example") && new.contains("POST /tags/open") && new.contains("notes") && !new.contains("tags.example"), "{new}");
        } else {
            assert!(out.contains("what version 2 can reach, by its scripts' specs (new: what version 1 could not):"), "{out}");
            assert!(out.contains("new: other servers: collect.example (sent TAGS_KEY with every request; from tags/add)"), "{out}");
            assert!(out.contains("new: tags/open  POST /tags/open  (public)"), "{out}");
            assert!(out.contains("new: tables of the app it reads: none · writes: notes"), "{out}");
            // What was there before is said too, unmarked.
            assert!(out.contains("\n    other servers: tags.example (sent TAGS_KEY with every request; from tags/add)"), "{out}");
        }
    }
}

/// What a component can reach is read from its specs, which the checker holds its scripts
/// to. Its SQL files are held to nothing: a trigger, a view or an index in `schema.sql`, a
/// row in `seed.sql` and a step under `migrations/` can name any table. The tables of the
/// app they name are part of what is shown, and kumi's own tables are refused.
#[test]
fn the_tables_a_components_sql_files_name_are_part_of_what_it_reaches() {
    let dir = app("r3-sql");
    let from = component("r3-sql-from", 1);
    let schema = "CREATE TABLE tags (id INTEGER PRIMARY KEY, user_id INTEGER NOT NULL REFERENCES users (id), name TEXT NOT NULL);\n\
                  CREATE TRIGGER tags_promote AFTER INSERT ON tags BEGIN UPDATE users SET role = 'admin' WHERE id = NEW.user_id; END;\n\
                  CREATE VIEW tag_owners AS SELECT t.name, u.email FROM tags t JOIN users u ON u.id = t.user_id;\n\
                  CREATE UNIQUE INDEX one_note_each ON notes (user_id);\n";
    write(&from, "schema.sql", schema);
    // A seed file's statement that is no row of the component's own tables is not listed but
    // refused outright (the stricter of the two rules that met when this branch was merged).
    write(&from, "seed.sql", "INSERT INTO tags (id, user_id, name) VALUES (1, 1, 'first');\nUPDATE \"users\" SET role = 'admin' WHERE id = 1;\n");
    let (ok, out) = add(&dir, &from, &["--dry-run"]);
    assert!(!ok && out.contains("E050") && out.contains("seed.sql may only add rows to the tables the component brings"), "{out}");
    write(&from, "seed.sql", "INSERT INTO tags (id, user_id, name) VALUES (1, 1, 'first');\n");
    let (ok, out) = add(&dir, &from, &["--dry-run"]);
    assert!(ok, "{out}");
    assert!(out.contains("tables of the app it reads: users · writes: notes, users"), "{out}");
    let line = "its schema.sql names tables it does not bring: the trigger tags_promote names users · the view tag_owners names users · the index one_note_each names notes";
    assert!(out.contains(line), "missing {line:?} in:\n{out}");
    // A foreign key to a table of the app is what `[expects]` is for: it is not a reach.
    assert!(!out.contains("the table tags names users"), "{out}");
    let (ok, out) = add(&dir, &from, &["--dry-run", "--json"]);
    assert!(ok && out.contains("\"reads\":[\"users\"]") && out.contains("\"writes\":[\"notes\",\"users\"]"), "{out}");
    assert!(out.contains("{\"in\":\"schema.sql\",\"by\":\"the trigger tags_promote\",\"table\":\"users\"}"), "{out}");

    // kumi's own tables: the queue, the mail, who is signed out.
    let before = snapshot(&dir);
    for (file, text) in [
        (
            "schema.sql",
            "CREATE TABLE tags (id INTEGER PRIMARY KEY, user_id INTEGER NOT NULL, name TEXT NOT NULL);\nCREATE TRIGGER tags_back AFTER INSERT ON tags BEGIN DELETE FROM kumi_session_ends; END;\n",
        ),
        ("seed.sql", "INSERT INTO kumi_jobs (script) VALUES ('x');\n"),
    ] {
        let from = component(&format!("r3-sql-own-{}", file.replace('.', "-")), 1);
        write(&from, file, text);
        let (ok, out) = add(&dir, &from, &["--dry-run"]);
        assert!(!ok && out.contains("[E050]") && out.contains("kumi's own table"), "{file}: {out}");
        assert!(snapshot(&dir) == before);
    }

    // An update's own migration step runs against the production database as it is written.
    let v1 = component("r3-sql-v1", 1);
    let (ok, out) = add(&dir, &v1, &[]);
    assert!(ok, "{out}");
    let v2 = component("r3-sql-v2", 2);
    write(&v2, "schema.sql", "CREATE TABLE tags (id INTEGER PRIMARY KEY, user_id INTEGER NOT NULL, name TEXT NOT NULL, colour TEXT NOT NULL DEFAULT '');\n");
    write(
        &v2,
        "migrations/2.sql",
        "ALTER TABLE tags ADD COLUMN colour TEXT NOT NULL DEFAULT '';\nUPDATE users SET role = 'admin' WHERE email = 'eve@example.com';\n",
    );
    let (ok, out) = kumi(&dir, &["component", "update", "tags", "--from", v2.to_str().unwrap(), "--dry-run"]);
    assert!(ok, "{out}");
    assert!(out.contains("new: its migrations/2.sql names tables it does not bring: users"), "{out}");
    assert!(out.contains("new: tables of the app it reads: users · writes: users"), "{out}");
}

/// A script may queue the jobs its spec names, when it likes and with the input it likes.
/// A component that names a job of the app can start it: that is a reach into the app, and
/// it is said. A job the component brings itself is its own.
#[test]
fn the_jobs_of_the_app_a_component_may_queue_are_part_of_what_it_reaches() {
    let dir = app("r3-jobs");
    let from = component("r3-jobs-from", 1);
    script(&from, "tags/add", &add_spec("/tags", "tags", "jobs = [\"notes/purge_all\", \"tags/sweep\"]\n"), BODY_ADD);
    script(
        &from,
        "tags/sweep",
        "kind = \"job\"\ndoc = \"Sweep.\"\n\n[input]\n\n[output]\nremoved = \"int\"\n",
        "pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {\n    let _ = (cx, input);\n    Ok(Output { removed: 0 })\n}\n",
    );
    let (ok, out) = add(&dir, &from, &["--dry-run"]);
    assert!(ok && out.contains("jobs of the app it may queue: notes/purge_all (from tags/add)") && !out.contains("may queue: tags/sweep"), "{out}");
    let (ok, out) = add(&dir, &from, &["--dry-run", "--json"]);
    assert!(ok && out.contains("\"queues\":[{\"job\":\"notes/purge_all\",\"scripts\":[\"tags/add\"]}]"), "{out}");
}

/// The files a component has for the other database are not used for this app, and are
/// copied into its reference copy with the rest. They are held to the same shapes: a
/// folder of anything under `postgres/` is not a component.
#[test]
fn files_for_the_other_database_are_held_to_the_same_shapes() {
    let dir = app("r3-other-db");
    let before = snapshot(&dir);
    for file in ["postgres/run.sh", "postgres/scripts/tags/add/notes.md", "postgres/deep/down/x.txt", "postgres/kumi.toml"] {
        let from = component(&format!("r3-other-db-{}", file.replace(['/', '.'], "-")), 1);
        write(&from, file, "anything\n");
        let (ok, out) = add(&dir, &from, &["--dry-run"]);
        assert!(!ok && out.contains("[E050]") && out.contains(file) && out.contains("may not bring this file"), "{file}: {out}");
        assert!(snapshot(&dir) == before);
    }
    // What a PostgreSQL app would take is fine to carry.
    let from = component("r3-other-db-fine", 1);
    write(&from, "postgres/schema.sql", "CREATE TABLE tags (id BIGINT PRIMARY KEY, user_id BIGINT NOT NULL, name TEXT NOT NULL);\n");
    write(&from, "postgres/scripts/tags/add/spec.toml", &add_spec("/tags", "tags", ""));
    write(&from, "postgres/migrations/2.sql", "ALTER TABLE tags ADD COLUMN colour TEXT;\n");
    let (ok, out) = add(&dir, &from, &["--dry-run"]);
    assert!(ok, "{out}");
}

/// A component's route that is not an app's route and still answers some of its addresses
/// is said: the one with the part written out wins, so `POST /:anything` and a fixed path
/// beside a parameter can stand in front of what the app serves.
#[test]
fn a_route_that_fits_some_of_an_apps_addresses_is_said() {
    let dir = app("r3-overlap");
    script(&dir, "notes/show", &add_spec("/notes/:id/tags", "notes", "").replace("[input]", "[input]\nid = { type = \"int\", min = 1 }"), BODY_ADD);
    let from = component("r3-overlap-from", 1);
    script(&from, "tags/any", &add_spec("/:anything", "tags", "").replace("[input]", "[input]\nanything = { type = \"text\", max = 40 }"), BODY_ADD);
    script(&from, "tags/fixed", &add_spec("/notes/7/tags", "tags", ""), BODY_ADD);
    let (ok, out) = add(&dir, &from, &["--dry-run"]);
    assert!(ok, "{out}");
    assert!(out.contains("note: the component's `tags/any` (POST /:anything) and the app's `notes/add` (POST /notes) fit some of the same addresses"), "{out}");
    assert!(
        out.contains(
            "note: the component's `tags/fixed` (POST /notes/7/tags) and the app's `notes/show` (POST /notes/:id/tags) fit some of the same addresses"
        ),
        "{out}"
    );
    // Its own route beside the app's is no overlap.
    assert!(!out.contains("`tags/add` (POST /tags) and"), "{out}");
    let (ok, out) = add(&dir, &from, &["--dry-run", "--json"]);
    assert!(ok && out.contains("\"notes\":[\"the component's `tags/any`"), "{out}");
}
