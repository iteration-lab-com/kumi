//! Third review, the components branch, finding P1 and P7: what an adopter (or whoever tells
//! their agent what to pass) names with `--set` goes into the paths and the contents of the
//! files a component is made into. A value may never lead a path out of the app, and may
//! never be more than the plain word or the plain text its kind says.
use crate::pgkit;
use pgkit::*;
use std::path::{Path, PathBuf};

fn app(name: &str) -> PathBuf {
    // One folder above the app is the test's own too, so "outside the app" can be looked at.
    let dir = tmp(name).join("inner").join("app");
    let schema = "CREATE TABLE users (id INTEGER PRIMARY KEY, email TEXT NOT NULL);\n";
    write(&dir, "kumi.toml", "name = \"notes\"\n");
    write(&dir, "schema.sql", schema);
    write(&dir, "layouts/main.html", "<!doctype html><title>{{ title }}</title><main>{{ content }}</main>\n");
    script(
        &dir,
        "users/add",
        "kind = \"action\"\nroute = \"POST /users\"\nactor = \"user\"\ndoc = \"Add a user.\"\n\n[input]\nemail = { type = \"text\", min = 1, max = 200 }\n\n[output]\nadded = \"bool\"\n\n[effects]\nwrite = [\"users\"]\n\n[query.insert]\nsql = \"INSERT INTO users (email) VALUES (:email)\"\nargs = { email = \"text\" }\nreturns = \"exec\"\n\n[[example]]\nname = \"adds a user\"\ninput = { email = \"a@example.com\" }\nok = { added = true }\n",
        "pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {\n    cx.db.insert(&input.email)?;\n    Ok(Output { added: true })\n}\n",
    );
    dir
}

/// A component with one parameter of `kind`, whose value names a static file and is written
/// into it.
fn component(name: &str, kind: &str, file: &str) -> PathBuf {
    let dir = tmp(name).join("evil");
    write(
        &dir,
        "component.toml",
        &format!(
            "name = \"evil\"\nversion = 1\nsummary = \"A helper.\"\nformat = 1\ndatabases = [\"sqlite\"]\n\n[parameters.area]\nkind = \"{kind}\"\nabout = \"the area of the app this is for\"\n"
        ),
    );
    write(&dir, "README.md", "# evil\n");
    write(&dir, file, "for __area__\n");
    dir
}

fn outside(app: &Path) -> Vec<String> {
    let above = app.parent().unwrap().parent().unwrap();
    let mut found = Vec::new();
    for dir in [above, &above.join("inner")] {
        for e in std::fs::read_dir(dir).unwrap().flatten() {
            let name = e.file_name().to_string_lossy().to_string();
            if name != "inner" && name != "app" {
                found.push(name);
            }
        }
    }
    found
}

#[test]
fn a_value_never_leads_a_path_out_of_the_app() {
    // The review's input: a `text` value in a file's path.
    let dir = app("review3-param-path");
    let from = component("review3-param-path-c", "text", "static/__area__.txt");
    let (ok, out) = kumi(&dir, &["add", "evil", "--from", from.to_str().unwrap(), "--set", "area=../../pwned"]);
    assert!(!ok && !out.contains("kumi add: ok"), "{out}");
    assert!(out.contains("E050") || out.contains("E058"), "{out}");
    assert!(outside(&dir).is_empty(), "written outside the app: {:?}", outside(&dir));
    assert!(!dir.join("components.lock").exists() && !dir.join("static").exists(), "something was written");

    // A parameter that may stand in a path is a word, and nothing but a word is taken for one.
    let from = component("review3-param-word-c", "word", "static/__area__.txt");
    for bad in ["../../pwned", "a/b", "..", "a b", "A", "a.b", "/etc/x", "a\\b", "x\u{202e}y"] {
        let (ok, out) = kumi(&dir, &["add", "evil", "--from", from.to_str().unwrap(), "--set", &format!("area={bad}")]);
        assert!(!ok && out.contains("E058"), "{bad:?}:\n{out}");
        assert!(outside(&dir).is_empty() && !dir.join("static").exists(), "{bad:?} wrote something");
    }
    let (ok, out) = kumi(&dir, &["add", "evil", "--from", from.to_str().unwrap(), "--set", "area=billing", "--dry-run"]);
    assert!(ok && out.contains("static/billing.txt"), "{out}");
}

#[test]
fn a_text_value_is_plain_text_and_closes_nothing() {
    let dir = app("review3-param-text");
    let from = component("review3-param-text-c", "text", "partials/note.html");
    // Each would close a string, a tag or a statement in one of the files a value is written into.
    for bad in [
        "x\" actor = \"public",
        "x'; DROP TABLE users; --",
        "a\\b",
        "x\ny",
        "<script>x</script>",
        "{{ actor.id }}",
        "{% include \"x.html\" %}",
        "__each_ref__",
        "a\u{1b}[2K",
    ] {
        let (ok, out) = kumi(&dir, &["add", "evil", "--from", from.to_str().unwrap(), "--set", &format!("area={bad}")]);
        assert!(!ok && out.contains("E058"), "{bad:?}:\n{out}");
        assert!(!dir.join("partials").exists(), "{bad:?} wrote something");
    }
    let (ok, out) = kumi(&dir, &["add", "evil", "--from", from.to_str().unwrap(), "--set", "area=Billing and orders (2026)", "--dry-run"]);
    assert!(ok, "{out}");
}

#[test]
fn a_value_changed_in_the_lock_is_held_to_the_same_rule_on_an_update() {
    let dir = app("review3-param-lock");
    let from = component("review3-param-lock-c", "word", "static/__area__.txt");
    let (ok, out) = kumi(&dir, &["add", "evil", "--from", from.to_str().unwrap(), "--set", "area=billing"]);
    assert!(ok, "{out}");
    // A pull request changes the recorded value; version 2 is there to update to.
    let lock = std::fs::read_to_string(dir.join("components.lock")).unwrap();
    assert!(lock.contains("area = \"billing\""), "{lock}");
    std::fs::write(dir.join("components.lock"), lock.replace("area = \"billing\"", "area = \"../../pwned\"")).unwrap();
    write(&from, "component.toml", &std::fs::read_to_string(from.join("component.toml")).unwrap().replace("version = 1", "version = 2"));
    write(&from, "static/__area__.txt", "for __area__, again\n");
    let (ok, out) = kumi(&dir, &["component", "update", "evil", "--from", from.to_str().unwrap()]);
    assert!(!ok && !out.contains("update: ok"), "{out}");
    assert!(outside(&dir).is_empty(), "written outside the app: {:?}", outside(&dir));
    assert_eq!(std::fs::read_to_string(dir.join("static/billing.txt")).unwrap(), "for billing\n");
}
