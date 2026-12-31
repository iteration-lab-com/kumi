//! `kumi land` and components: two branches that each add a component land one after the
//! other. The lock is combined component by component, both reference copies stay, the
//! second branch's migration takes the next number and the lock's record follows it, and
//! the schema and seed files hold both. A component added by both branches lands once, and a
//! branch that changed a component so that its own examples fail does not land.
use crate::pgkit;
use pgkit::*;
use std::path::{Path, PathBuf};
use std::process::Command;

/// Git as the tests and `kumi land` see it: no user or system configuration, a fixed author.
fn git_env(cmd: &mut Command) -> &mut Command {
    cmd.env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_AUTHOR_NAME", "Test")
        .env("GIT_AUTHOR_EMAIL", "test@example.com")
        .env("GIT_COMMITTER_NAME", "Test")
        .env("GIT_COMMITTER_EMAIL", "test@example.com")
}

fn git(dir: &Path, args: &[&str]) -> String {
    let out = git_env(Command::new("git").arg("-C").arg(dir).args(args)).output().expect("run git");
    assert!(out.status.success(), "git {args:?}: {}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

fn run(dir: &Path, args: &[&str]) -> (bool, String) {
    let out = git_env(Command::new(kumi_bin()).args(args).arg("--dir").arg(dir)).output().expect("run kumi");
    (out.status.success(), format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr)))
}

/// A small app with a seed file and one migration, committed on `main`.
fn repo(name: &str) -> PathBuf {
    let dir = tmp(name);
    let schema =
        "CREATE TABLE notes (id INTEGER PRIMARY KEY, owner_id INTEGER NOT NULL, body TEXT NOT NULL);\nCREATE INDEX notes_owner ON notes (owner_id, id);\n";
    write(&dir, "kumi.toml", "name = \"notes\"\nformat = 1\nschema = \"schema.sql\"\nseed = \"seed.sql\"\n");
    write(&dir, "schema.sql", schema);
    write(&dir, "migrations/0001_init.sql", schema);
    write(&dir, "seed.sql", "INSERT INTO notes (id, owner_id, body) VALUES (1, 1, 'first');\n");
    write(&dir, "layouts/main.html", "<!doctype html><title>{{ title }}</title><main>{{ content }}</main>\n");
    write(&dir, ".gitignore", ".kumi/\n");
    script(
        &dir,
        "notes/add",
        "kind = \"action\"\nroute = \"POST /notes\"\nactor = \"user\"\ndoc = \"Add a note.\"\n\n[input]\nbody = { type = \"text\", min = 1, max = 500 }\n\n[output]\nadded = \"bool\"\n\n[effects]\nwrite = [\"notes\"]\n\n[query.insert]\nsql = \"INSERT INTO notes (owner_id, body) VALUES (:owner_id, :body)\"\nargs = { owner_id = \"int\", body = \"text\" }\nreturns = \"exec\"\n\n[[example]]\nname = \"adds a note\"\ninput = { body = \"hello\" }\nok = { added = true }\n",
        "pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {\n    cx.db.insert(cx.actor.id, &input.body)?;\n    Ok(Output { added: true })\n}\n",
    );
    git(&dir, &["init", "-q", "-b", "main"]);
    git(&dir, &["add", "-A"]);
    git(&dir, &["commit", "-q", "-m", "The app"]);
    dir
}

/// A branch from `main` that adds one component and commits it.
fn branch_with(dir: &Path, branch: &str, component: &str) {
    git(dir, &["checkout", "-q", "-b", branch, "main"]);
    let (ok, out) = run(dir, &["add", component]);
    assert!(ok, "{out}");
    git(dir, &["add", "-A"]);
    git(dir, &["commit", "-q", "-m", &format!("Add {component}")]);
}

fn show(dir: &Path, file: &str) -> String {
    git(dir, &["show", &format!("main:{file}")])
}

#[test]
fn two_branches_that_each_add_a_component_both_land() {
    let dir = repo("land-components");
    branch_with(&dir, "with-notifications", "notifications");
    branch_with(&dir, "with-flags", "feature-flags");
    // As text the two branches wrote the same places: the end of the schema and seed files,
    // migration 0002, and the lock.
    assert!(dir.join("migrations/0002_add_feature_flags.sql").exists());

    git(&dir, &["checkout", "-q", "with-notifications"]);
    let (ok, out) = run(&dir, &["land"]);
    assert!(ok && out.contains("kumi land: ok"), "{out}");
    git(&dir, &["checkout", "-q", "with-flags"]);
    let (ok, out) = run(&dir, &["land"]);
    assert!(ok && out.contains("kumi land: ok"), "{out}");
    assert!(out.contains("settled[E306] components.lock") && out.contains("combined component by component"), "{out}");
    assert!(out.contains("settled[E304] migrations/0003_add_feature_flags.sql"), "{out}");

    // On main: both components, each whole.
    let lock: toml::Table = show(&dir, "components.lock").parse().unwrap();
    assert_eq!(lock.keys().map(String::as_str).collect::<Vec<_>>(), ["feature-flags", "notifications"]);
    // The second migration took the next number, and the lock's record of it followed.
    assert_eq!(lock["notifications"]["migration"].as_str(), Some("0002_add_notifications.sql"));
    assert_eq!(lock["feature-flags"]["migration"].as_str(), Some("0003_add_feature_flags.sql"));
    let files = git(&dir, &["ls-tree", "-r", "--name-only", "main"]);
    for file in [
        "migrations/0002_add_notifications.sql",
        "migrations/0003_add_feature_flags.sql",
        "components/notifications/component.toml",
        "components/notifications/scripts/notifications/list/spec.toml",
        "components/feature-flags/component.toml",
        "components/feature-flags/scripts/flags/check/spec.toml",
        "scripts/notifications/send/body.rs",
        "scripts/flags/set/spec.toml",
    ] {
        assert!(files.lines().any(|l| l == file), "main lacks {file}:\n{files}");
    }
    assert!(!files.contains("0002_add_feature_flags.sql"), "{files}");
    let schema = show(&dir, "schema.sql");
    assert!(
        schema.contains("CREATE TABLE notifications (") && schema.contains("CREATE TABLE feature_flags (") && schema.starts_with("CREATE TABLE notes ("),
        "{schema}"
    );
    let seed = show(&dir, "seed.sql");
    assert!(seed.contains("INSERT INTO notifications") && seed.contains("INSERT INTO feature_flags") && seed.starts_with("INSERT INTO notes"), "{seed}");

    // What landed is a sound app, with both components as they were copied.
    git(&dir, &["checkout", "-q", "main"]);
    let (ok, out) = run(&dir, &["test"]);
    assert!(ok && out.contains("12 scripts in 3 shards"), "{out}");
    let (ok, status) = run(&dir, &["component", "status"]);
    assert!(ok && status.matches("0 changed in the app · 0 removed").count() == 2 && status.matches("as it was added").count() == 2, "{status}");
    assert!(status.contains("schema: 3 statements as copied") && status.contains("schema: 1 statement as copied"), "{status}");
}

#[test]
fn a_component_two_branches_both_added_lands_once_and_a_change_that_breaks_its_examples_does_not_land() {
    let dir = repo("land-components-same");
    branch_with(&dir, "first", "audit-log");
    branch_with(&dir, "second", "audit-log");
    // The second branch also changed the component's page, and dropped what its examples expect.
    write(
        &dir,
        "scripts/audit/list/view.html",
        "<h1>Our audit log</h1>\n{% for e in entries %}<p>{{ e.action }} {{ e.subject }}</p>{% end %}\n{% if older %}<a href=\"/audit?before={{ older }}\">Older</a>{% end %}{{ filter }}\n",
    );
    git(&dir, &["commit", "-q", "-am", "Our own look"]);
    branch_with(&dir, "third", "audit-log");
    // (A commit of its own, so that it is not the very commit `first` made.)
    write(&dir, "NOTES.md", "The audit log was added on this branch too.\n");
    git(&dir, &["add", "-A"]);
    git(&dir, &["commit", "-q", "-m", "A note"]);

    git(&dir, &["checkout", "-q", "first"]);
    let (ok, out) = run(&dir, &["land"]);
    assert!(ok, "{out}");
    // The same component, added the same way: it is on main already, and lands as nothing new.
    git(&dir, &["checkout", "-q", "third"]);
    let (ok, out) = run(&dir, &["land"]);
    assert!(ok && out.contains("kumi land: ok"), "{out}");
    let lock: toml::Table = show(&dir, "components.lock").parse().unwrap();
    assert_eq!(lock.len(), 1);
    assert_eq!(git(&dir, &["ls-tree", "-r", "--name-only", "main", "migrations"]).lines().count(), 2, "one migration for one component");
    assert_eq!(show(&dir, "schema.sql").matches("CREATE TABLE audit_log").count(), 1);
    // A branch that changed the component's page so that its own examples no longer hold:
    // the component came with its contract, and a landing holds the app to it.
    git(&dir, &["checkout", "-q", "second"]);
    let before = git(&dir, &["rev-parse", "main"]);
    let (ok, out) = run(&dir, &["land"]);
    assert!(!ok && out.contains("conflict[E311] scripts/audit/list") && out.contains("the page does not contain \"user 7\""), "{out}");
    assert_eq!(git(&dir, &["rev-parse", "main"]), before, "a refused landing moved main");
}
