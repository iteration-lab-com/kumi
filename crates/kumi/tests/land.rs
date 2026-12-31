//! `kumi land`: a branch of work comes onto the target branch by contract. Every test here
//! builds a git repository of its own in the temp folder, with no remote.
//!
//!   cargo test -p kumi --test land -- --nocapture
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

/// Something no earlier run of these tests wrote, so that a changed script is one the build
/// cache has never seen.
fn nonce() -> String {
    format!("{}_{}", std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos())
}

const SCHEMA: &str =
    "CREATE TABLE notes (id INTEGER PRIMARY KEY, owner_id INTEGER NOT NULL, body TEXT NOT NULL, tag TEXT);\nCREATE INDEX notes_owner ON notes (owner_id);\n";

fn add_spec(route: &str) -> String {
    format!(
        r#"kind = "action"
route = "POST {route}"
actor = "user"

[input]
body = {{ type = "text", max = 100 }}

[output]
id = "int"

[effects]
write = ["notes"]

[query.insert]
sql = "INSERT INTO notes (owner_id, body) VALUES (:owner_id, :body)"
args = {{ owner_id = "int", body = "text" }}
returns = "id"

[[example]]
name = "adds a note"
input = {{ body = "hello" }}
ok = {{ id = 1 }}
"#
    )
}

fn add_body(mark: &str) -> String {
    format!(
        "// {mark}\npub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {{\n    let id = cx.db.insert(cx.actor.id, &input.body)?;\n    Ok(Output {{ id }})\n}}\n"
    )
}

fn count_spec(route: &str, sql: &str) -> String {
    format!(
        r#"kind = "action"
route = "POST {route}"
actor = "user"

[input]

[output]
n = "int"

[effects]
read = ["notes"]

[query.n]
sql = "{sql}"
args = {{ owner_id = "int" }}
returns = "scalar:int"

[[example]]
name = "counts"
input = {{}}
ok = {{ n = 0 }}
"#
    )
}

const COUNT_BODY: &str = "pub fn run(cx: &mut Cx, _input: Input) -> Result<Output, Error> {\n    Ok(Output { n: cx.db.n(cx.actor.id)? })\n}\n";

/// A repository on `main` holding an app with `shards` shards of one script each (`g<i>/add`).
fn repo(name: &str, shards: usize) -> PathBuf {
    let dir = tmp(name);
    write(&dir, "kumi.toml", "name = \"landing\"\n");
    write(&dir, "schema.sql", SCHEMA);
    write(&dir, ".gitignore", ".kumi/\n");
    let mark = nonce();
    for i in 0..shards {
        script(&dir, &format!("g{i}/add"), &add_spec(&format!("/g{i}/notes")), &add_body(&mark));
    }
    git(&dir, &["init", "-q", "-b", "main"]);
    git(&dir, &["add", "-A"]);
    git(&dir, &["commit", "-q", "-m", "the app"]);
    dir
}

fn commit_all(dir: &Path, message: &str) {
    git(dir, &["add", "-A"]);
    git(dir, &["commit", "-q", "-m", message]);
}

fn branch(dir: &Path, name: &str, from: &str) {
    git(dir, &["switch", "-q", "-c", name, from]);
}

fn head(dir: &Path, name: &str) -> String {
    git(dir, &["rev-parse", name])
}

#[test]
fn ten_branches_land_one_after_another_and_each_verifies_its_own_shard() {
    let dir = repo("ten", 10);
    let start = head(&dir, "main");
    // Everything on main has been tested once, as it would have been by whoever landed it.
    let (ok, out) = run(&dir, &["test"]);
    assert!(ok && out.contains("20 tests passed"), "{out}");
    // Ten agents start from the same commit. Five change a script, five add one, each in a shard of its own.
    for i in 0..10 {
        branch(&dir, &format!("work{i}"), &start);
        match i % 2 {
            0 => write(&dir, &format!("scripts/g{i}/add/body.rs"), &add_body(&format!("changed by work{i} {}", nonce()))),
            _ => script(
                &dir,
                &format!("g{i}/count"),
                &count_spec(&format!("/g{i}/count"), "SELECT COUNT(*) FROM notes WHERE owner_id = :owner_id"),
                &format!("// {}\n{COUNT_BODY}", nonce()),
            ),
        }
        commit_all(&dir, &format!("work {i}"));
    }
    // They land one after another. Nobody rebases: from the second on, main has moved since the branch began.
    for i in 0..10 {
        git(&dir, &["switch", "-q", &format!("work{i}")]);
        let before = head(&dir, "main");
        let (ok, out) = run(&dir, &["land"]);
        println!("{out}");
        assert!(ok, "work{i}: {out}");
        let script = if i % 2 == 0 { format!("g{i}/add") } else { format!("g{i}/count") };
        assert!(out.contains(&format!("this branch: 1 script {} ({script})", if i % 2 == 0 { "changed" } else { "added" })), "{out}");
        // Only the shard the branch touched does any work; the other nine are on record.
        assert!(out.contains("1 shard compiled and tested for this landing, 9 known already"), "work{i}: {out}");
        assert!(out.contains("nothing was pushed"), "{out}");
        // The target moved by exactly one commit, whose parents are where it was and the branch.
        let after = head(&dir, "main");
        assert_ne!(before, after);
        assert_eq!(git(&dir, &["rev-parse", "main^1"]), before);
        assert_eq!(git(&dir, &["rev-parse", "main^2"]), head(&dir, &format!("work{i}")));
        let message = git(&dir, &["log", "-1", "--format=%B", "main"]);
        assert!(
            message.starts_with(&format!("Land work{i}: 1 script")) && message.contains(&script) && message.contains("1 shard verified, 9 known already"),
            "{message}"
        );
        // The branch itself is left as it was.
        assert_eq!(git(&dir, &["rev-parse", "--abbrev-ref", "HEAD"]), format!("work{i}"));
    }
    // Main holds all ten changes, and is the app the last landing verified: nothing left to run.
    git(&dir, &["switch", "-q", "main"]);
    for i in 0..10 {
        let file = if i % 2 == 0 { format!("scripts/g{i}/add/body.rs") } else { format!("scripts/g{i}/count/body.rs") };
        let text = std::fs::read_to_string(dir.join(&file)).unwrap();
        assert!(i % 2 == 1 || text.contains(&format!("changed by work{i}")), "{file}: {text}");
    }
    let (ok, out) = run(&dir, &["test"]);
    assert!(ok && out.contains("30 tests passed (0 shards run, 10 unchanged)"), "{out}");
    // A branch that is already on main has nothing to land.
    git(&dir, &["switch", "-q", "work3"]);
    let (ok, out) = run(&dir, &["land"]);
    assert!(ok && out.contains("nothing to land"), "{out}");
}

#[test]
fn two_branches_that_change_the_same_script_conflict() {
    let dir = repo("same", 2);
    let start = head(&dir, "main");
    for who in ["first", "second"] {
        branch(&dir, who, &start);
        write(&dir, "scripts/g0/add/body.rs", &add_body(&format!("{who} {}", nonce())));
        commit_all(&dir, who);
    }
    git(&dir, &["switch", "-q", "first"]);
    let (ok, out) = run(&dir, &["land"]);
    assert!(ok, "{out}");
    let landed = head(&dir, "main");
    git(&dir, &["switch", "-q", "second"]);
    let (ok, out) = run(&dir, &["land"]);
    assert!(!ok, "{out}");
    assert!(out.contains("conflict[E301] scripts/g0/add: the same script was changed on both sides"), "{out}");
    assert!(out.contains("this branch (second): changed (body.rs)") && out.contains("main: changed (body.rs)"), "{out}");
    assert!(out.contains("fix: a script has one author at a time") && out.contains("`main` was not moved"), "{out}");
    assert_eq!(head(&dir, "main"), landed);
    // As data, for whoever runs many agents.
    let (ok, out) = run(&dir, &["land", "--json"]);
    let line = out.lines().find(|l| l.starts_with('{')).unwrap_or_else(|| panic!("no JSON in:\n{out}"));
    let json = kumi_rt::json::parse(line).unwrap_or_else(|e| panic!("{e}: {line}"));
    assert!(!ok && json.get("landed") == Some(&kumi_rt::json::Json::Bool(false)), "{line}");
    let conflict = match json.get("conflicts") {
        Some(kumi_rt::json::Json::Arr(list)) if list.len() == 1 => &list[0],
        other => panic!("{other:?}"),
    };
    assert_eq!(conflict.get("code").and_then(|c| c.as_str()), Some("E301"));
    assert_eq!(conflict.get("file").and_then(|c| c.as_str()), Some("scripts/g0/add"));
    assert_eq!(json.get("branch").and_then(|c| c.as_str()), Some("second"));
    // The same change made on both sides is no conflict; and a change to the other script lands.
    branch(&dir, "third", &start);
    write(&dir, "scripts/g1/add/body.rs", &add_body(&format!("third {}", nonce())));
    commit_all(&dir, "third");
    let (ok, out) = run(&dir, &["land"]);
    assert!(ok && out.contains("main since: 1 script changed (g0/add)"), "{out}");
}

#[test]
fn two_branches_that_each_add_a_migration_are_renumbered_and_give_the_schema() {
    let dir = repo("migrations", 1);
    write(&dir, "migrations/0001_init.sql", SCHEMA);
    commit_all(&dir, "the first migration");
    let start = head(&dir, "main");
    for (who, table) in [("tags", "tags"), ("labels", "labels")] {
        branch(&dir, who, &start);
        let create = format!("CREATE TABLE {table} (id INTEGER PRIMARY KEY, note_id INTEGER NOT NULL REFERENCES notes (id), name TEXT NOT NULL);\n");
        // Both append to schema.sql, which merging by text refuses, and both take number 0002.
        write(&dir, "schema.sql", &format!("{SCHEMA}{create}"));
        write(&dir, &format!("migrations/0002_add_{table}.sql"), &create);
        let (ok, out) = run(&dir, &["check"]);
        assert!(ok, "{who}: {out}");
        commit_all(&dir, who);
    }
    git(&dir, &["switch", "-q", "tags"]);
    let (ok, out) = run(&dir, &["land"]);
    assert!(ok && !out.contains("settled["), "{out}");
    git(&dir, &["switch", "-q", "labels"]);
    let (ok, out) = run(&dir, &["land"]);
    println!("{out}");
    assert!(ok, "{out}");
    assert!(out.contains("settled[E304] migrations/0003_add_labels.sql: renumbered from 0002_add_labels.sql"), "{out}");
    assert!(out.contains("settled[E302] schema.sql: both sides changed this file in different statements"), "{out}");
    // What landed: three migrations in order, and a schema.sql with both tables...
    assert_eq!(
        git(&dir, &["ls-tree", "--name-only", "main", "migrations/"]),
        "migrations/0001_init.sql\nmigrations/0002_add_tags.sql\nmigrations/0003_add_labels.sql"
    );
    let schema = git(&dir, &["show", "main:schema.sql"]);
    assert!(schema.contains("CREATE TABLE tags") && schema.contains("CREATE TABLE labels") && !schema.contains("<<<<"), "{schema}");
    assert!(git(&dir, &["log", "-1", "--format=%B", "main"]).contains("Settled while landing [E304] migrations/0003_add_labels.sql"));
    // ...and the migrations, run in order, give exactly that schema: the check `land` ran says so again.
    git(&dir, &["switch", "-q", "main"]);
    let (ok, out) = run(&dir, &["migrate", "status"]);
    assert!(ok && out.contains("0003_add_labels.sql") && out.contains("give schema.sql"), "{out}");
    let (ok, out) = run(&dir, &["check"]);
    assert!(ok, "{out}");
    // Two branches that change the same table are a conflict, not a merge.
    let start = head(&dir, "main");
    for (who, column) in [("pinned", "pinned INTEGER"), ("colour", "colour TEXT")] {
        branch(&dir, who, &start);
        let text = std::fs::read_to_string(dir.join("schema.sql")).unwrap().replace("tag TEXT);", &format!("tag TEXT, {column});"));
        write(&dir, "schema.sql", &text);
        write(&dir, &format!("migrations/0004_{who}.sql"), &format!("ALTER TABLE notes ADD COLUMN {column};\n"));
        commit_all(&dir, who);
    }
    let (ok, out) = run(&dir, &["land"]);
    assert!(ok, "{out}");
    git(&dir, &["switch", "-q", "pinned"]);
    let moved = head(&dir, "main");
    let (ok, out) = run(&dir, &["land"]);
    assert!(!ok && out.contains("conflict[E302] schema.sql: both sides changed the definition of table notes"), "{out}");
    assert!(out.contains("pinned INTEGER") && out.contains("colour TEXT"), "{out}");
    assert_eq!(head(&dir, "main"), moved);
}

#[test]
fn a_merge_that_text_accepts_and_a_check_refuses_does_not_move_the_target() {
    let dir = repo("dropped", 2);
    let start = head(&dir, "main");
    // One branch drops a column nobody uses yet.
    branch(&dir, "drop_tag", &start);
    write(&dir, "schema.sql", &SCHEMA.replace(", tag TEXT", ""));
    commit_all(&dir, "drop notes.tag");
    // Another, begun before that, adds a script that reads the column. Each passes on its own.
    branch(&dir, "by_tag", &start);
    script(&dir, "g1/tagged", &count_spec("/g1/tagged", "SELECT COUNT(*) FROM notes WHERE owner_id = :owner_id AND tag = 'x'"), COUNT_BODY);
    let (ok, out) = run(&dir, &["check"]);
    assert!(ok, "{out}");
    commit_all(&dir, "count tagged notes");
    git(&dir, &["switch", "-q", "drop_tag"]);
    let (ok, out) = run(&dir, &["land"]);
    assert!(ok, "{out}");
    let moved = head(&dir, "main");
    // The two touch different files, so git merges them without a word.
    git(&dir, &["switch", "-q", "by_tag"]);
    assert!(Command::new("git").arg("-C").arg(&dir).args(["merge-tree", "--write-tree", "main", "by_tag"]).output().unwrap().status.success());
    // The merged app does not pass its checks, and `land` says why in its own terms.
    for args in [&["land", "--check"][..], &["land"][..]] {
        let (ok, out) = run(&dir, args);
        println!("{out}");
        assert!(!ok, "{out}");
        assert!(
            out.contains("conflict[E303] scripts/g1/tagged/spec.toml: table `notes`, which this script uses, was changed on `main` since this branch began"),
            "{out}"
        );
        assert!(out.contains("[E101]") && out.contains("no such column: tag"), "{out}");
        assert!(out.contains("this branch (by_tag): added scripts/g1/tagged") && out.contains("main: changed the definition of `notes`"), "{out}");
        assert!(out.contains("`main` was not moved"), "{out}");
        assert_eq!(head(&dir, "main"), moved);
    }
    // After the fix the land goes through. (`git merge` here is the agent taking the new schema in.)
    git(&dir, &["merge", "-q", "--no-edit", "main"]);
    write(&dir, "scripts/g1/tagged/spec.toml", &count_spec("/g1/tagged", "SELECT COUNT(*) FROM notes WHERE owner_id = :owner_id AND body = 'x'"));
    commit_all(&dir, "count by body instead");
    let (ok, out) = run(&dir, &["land"]);
    assert!(ok, "{out}");
    // The other way round: the branch that changes the table lands second, and breaks a script that is on the target.
    let dir = repo("dropped_second", 2);
    let start = head(&dir, "main");
    branch(&dir, "by_tag", &start);
    script(&dir, "g1/tagged", &count_spec("/g1/tagged", "SELECT COUNT(*) FROM notes WHERE owner_id = :owner_id AND tag = 'x'"), COUNT_BODY);
    commit_all(&dir, "count tagged notes");
    let (ok, out) = run(&dir, &["land"]);
    assert!(ok, "{out}");
    branch(&dir, "drop_tag", &start);
    write(&dir, "schema.sql", &SCHEMA.replace(", tag TEXT", ""));
    commit_all(&dir, "drop notes.tag");
    let moved = head(&dir, "main");
    let (ok, out) = run(&dir, &["land"]);
    assert!(
        !ok && out.contains("conflict[E303]") && out.contains("this branch changed table `notes`, and a script on `main` that uses it no longer passes"),
        "{out}"
    );
    assert_eq!(head(&dir, "main"), moved);
}

#[test]
fn a_route_claimed_twice_and_other_reasons_not_to_land() {
    let dir = repo("claims", 2);
    let start = head(&dir, "main");
    // Two branches add different scripts with one route.
    for (who, id) in [("a", "g0/again"), ("b", "g1/again")] {
        branch(&dir, who, &start);
        script(
            &dir,
            id,
            &add_spec("/again/:id").replace("[input]", "[input]\nid = \"int\"").replace("input = { body", "input = { id = 1, body"),
            &add_body(&nonce()),
        );
        commit_all(&dir, who);
    }
    let (ok, out) = run(&dir, &["land"]);
    assert!(ok, "{out}");
    git(&dir, &["switch", "-q", "a"]);
    let (ok, out) = run(&dir, &["land"]);
    assert!(!ok && out.contains("conflict[E305] scripts/g0/again/spec.toml: route POST /again/: is claimed twice"), "{out}");
    assert!(out.contains("this branch (a): g0/again takes it") && out.contains("main: g1/again takes it"), "{out}");
    // What is not committed would stay behind: refused, with the files.
    branch(&dir, "loose", &start);
    write(&dir, "scripts/g0/add/body.rs", &add_body("committed"));
    commit_all(&dir, "one change");
    write(&dir, "scripts/g0/add/body.rs", &add_body("not committed"));
    script(&dir, "g0/new", &add_spec("/g0/new"), &add_body("never added"));
    write(&dir, "notes.txt", "a file kumi does not read is nobody's business\n");
    let (ok, out) = run(&dir, &["land"]);
    assert!(!ok && out.contains("error[E300]") && out.contains("3 files in the app folder are not committed"), "{out}");
    assert!(out.contains("scripts/g0/add/body.rs") && out.contains("scripts/g0/new/spec.toml") && !out.contains("notes.txt"), "{out}");
    git(&dir, &["checkout", "-q", "--", "."]);
    std::fs::remove_dir_all(dir.join("scripts/g0/new")).unwrap();
    // --check decides and verifies, and moves nothing.
    let before = head(&dir, "main");
    let (ok, out) = run(&dir, &["land", "--check"]);
    assert!(ok && out.contains("can land on `main`; --check moves nothing"), "{out}");
    assert_eq!(head(&dir, "main"), before);
    // A file both sides changed that is neither a script nor SQL is left to its authors.
    for (who, login) in [("x", "/in"), ("y", "/login")] {
        branch(&dir, who, &start);
        write(&dir, "kumi.toml", &format!("name = \"landing\"\nlogin = \"{login}\"\n"));
        commit_all(&dir, who);
    }
    let (ok, out) = run(&dir, &["land", "main"]);
    assert!(ok, "{out}");
    git(&dir, &["switch", "-q", "x"]);
    let (ok, out) = run(&dir, &["land"]);
    assert!(!ok && out.contains("conflict[E306] kumi.toml: changed on both sides, and git could not combine the two versions"), "{out}");
    // No such target, and the target itself.
    let (ok, out) = run(&dir, &["land", "nowhere"]);
    assert!(!ok && out.contains("there is no local branch `nowhere`"), "{out}");
    git(&dir, &["switch", "-q", "main"]);
    let (ok, out) = run(&dir, &["land"]);
    assert!(!ok && out.contains("this checkout is on `main` itself"), "{out}");
    // Outside a repository there is nothing to land.
    let plain = tmp("no-repo");
    write(&plain, "kumi.toml", "name = \"x\"\n");
    let (ok, out) = run(&plain, &["land"]);
    assert!(!ok && out.contains("is not inside a git repository"), "{out}");
}

#[test]
fn a_checkout_of_the_target_follows_it_and_an_app_in_a_subfolder_lands() {
    // The app lives in a folder of a larger repository; main is checked out in the first
    // worktree, and the work happens in a second one.
    let top = tmp("worktrees");
    let app = top.join("apps/landing");
    write(&app, "kumi.toml", "name = \"landing\"\n");
    write(&app, "schema.sql", SCHEMA);
    write(&top, ".gitignore", ".kumi/\n");
    write(&top, "README.md", "a repository with more in it than the app\n");
    script(&app, "g0/add", &add_spec("/g0/notes"), &add_body(&nonce()));
    git(&top, &["init", "-q", "-b", "main"]);
    commit_all(&top, "the app");
    let work = tmp("worktrees-work");
    git(&top, &["worktree", "add", "-q", "-b", "work", work.to_str().unwrap()]);
    let mark = nonce();
    write(&work.join("apps/landing"), "scripts/g0/add/body.rs", &add_body(&mark));
    write(&work, "README.md", "changed outside the app\n");
    commit_all(&work, "work");
    // Something not committed in the main checkout that the landing does not touch stays.
    write(&top, "todo.txt", "mine\n");
    let (ok, out) = run(&work.join("apps/landing"), &["land"]);
    assert!(ok, "{out}");
    // The main checkout has the landed files, with nothing staged or modified.
    assert!(std::fs::read_to_string(app.join("scripts/g0/add/body.rs")).unwrap().contains(&mark));
    assert_eq!(std::fs::read_to_string(top.join("README.md")).unwrap(), "changed outside the app\n");
    assert_eq!(git(&top, &["status", "--porcelain"]), "?? todo.txt");
    assert_eq!(git(&top, &["rev-parse", "HEAD^2"]), head(&work, "work"));
    // A change in the main checkout to a file being landed stops the move, and nothing is lost.
    write(&work.join("apps/landing"), "scripts/g0/add/body.rs", &add_body(&nonce()));
    commit_all(&work, "more work");
    write(&app, "scripts/g0/add/body.rs", &add_body("edited in the main checkout"));
    let before = head(&top, "main");
    let (ok, out) = run(&work.join("apps/landing"), &["land"]);
    assert!(!ok && out.contains("conflict[E307] main: `main` could not be moved") && out.contains("checked out at"), "{out}");
    assert_eq!(head(&top, "main"), before);
    assert!(std::fs::read_to_string(app.join("scripts/g0/add/body.rs")).unwrap().contains("edited in the main checkout"));
    let _ = std::fs::remove_dir_all(&work);
}

const JOB_SPEC: &str = r#"kind = "job"

[input]
owner = { type = "int", min = 1 }

[output]
n = "int"

[effects]
read = ["notes"]

[query.n]
sql = "SELECT COUNT(*) FROM notes WHERE owner_id = :owner_id"
args = { owner_id = "int" }
returns = "scalar:int"

[[example]]
name = "counts"
input = { owner = 1 }
ok = { n = 0 }
"#;

const JOB_BODY: &str = "pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {\n    Ok(Output { n: cx.db.n(input.owner)? })\n}\n";

#[test]
fn a_job_name_claimed_by_two_scripts_is_a_conflict() {
    let dir = repo("job-claims", 1);
    let start = head(&dir, "main");
    // A job is queued as `cx.jobs.<shard>_<name>`: `tidy/up_now` and `tidy_up/now` are one name.
    // Each branch is a valid app by itself.
    for (who, id) in [("one", "tidy/up_now"), ("other", "tidy_up/now")] {
        branch(&dir, who, &start);
        script(&dir, id, JOB_SPEC, JOB_BODY);
        let (ok, out) = run(&dir, &["check"]);
        assert!(ok, "{who}: {out}");
        commit_all(&dir, who);
    }
    let (ok, out) = run(&dir, &["land"]);
    assert!(ok, "{out}");
    git(&dir, &["switch", "-q", "one"]);
    let moved = head(&dir, "main");
    let (ok, out) = run(&dir, &["land"]);
    assert!(!ok && out.contains("conflict[E305] scripts/tidy/up_now/spec.toml: the job name `tidy_up_now` is claimed twice"), "{out}");
    assert!(out.contains("this branch (one): job tidy/up_now") && out.contains("main: job tidy_up/now"), "{out}");
    assert!(out.contains("fix: rename scripts/tidy/up_now"), "{out}");
    assert_eq!(head(&dir, "main"), moved, "a conflict moves nothing");
    // Renamed, as the fix line says, it lands.
    git(&dir, &["mv", "scripts/tidy/up_now", "scripts/tidy/sweep"]);
    commit_all(&dir, "another name");
    let (ok, out) = run(&dir, &["land"]);
    assert!(ok, "{out}");
    let scripts = git(&dir, &["ls-tree", "-r", "--name-only", "main", "scripts/"]);
    assert!(scripts.contains("scripts/tidy/sweep/spec.toml") && scripts.contains("scripts/tidy_up/now/spec.toml"), "{scripts}");
}

#[test]
fn an_old_migration_rewritten_on_both_sides_is_a_conflict() {
    let dir = repo("rewritten", 1);
    write(&dir, "migrations/0001_init.sql", SCHEMA);
    commit_all(&dir, "the first migration");
    let start = head(&dir, "main");
    // Both branches edit the migration that was there when they began, each its own way.
    for (who, note) in [("left", "-- the notes of a user\n"), ("right", "-- notes, one row each\n")] {
        branch(&dir, who, &start);
        write(&dir, "migrations/0001_init.sql", &format!("{note}{SCHEMA}"));
        commit_all(&dir, who);
    }
    let (ok, out) = run(&dir, &["land"]);
    assert!(ok, "{out}");
    git(&dir, &["switch", "-q", "left"]);
    let moved = head(&dir, "main");
    let (ok, out) = run(&dir, &["land"]);
    assert!(!ok && out.contains("conflict[E304] migrations/0001_init.sql: a migration that existed when this branch began was changed on both sides"), "{out}");
    assert!(out.contains("this branch (left): changed it") && out.contains("main: changed it"), "{out}");
    assert_eq!(head(&dir, "main"), moved, "a conflict moves nothing");
    // The fix line's way: the target's version of the old file, this branch's change in a new one.
    assert!(out.contains("git checkout main -- <path>") && out.contains("kumi migrate new <name>"), "{out}");
    git(&dir, &["checkout", "-q", "main", "--", "migrations/0001_init.sql"]);
    let schema = format!("{SCHEMA}CREATE TABLE marks (id INTEGER PRIMARY KEY, note_id INTEGER NOT NULL REFERENCES notes (id));\n");
    write(&dir, "schema.sql", &schema);
    let (ok, out) = run(&dir, &["migrate", "new", "marks"]);
    assert!(ok, "{out}");
    commit_all(&dir, "the change as a migration of its own");
    let (ok, out) = run(&dir, &["land"]);
    assert!(ok, "{out}");
    assert_eq!(git(&dir, &["ls-tree", "--name-only", "main", "migrations/"]), "migrations/0001_init.sql\nmigrations/0002_marks.sql");
    assert!(git(&dir, &["show", "main:migrations/0001_init.sql"]).starts_with("-- notes, one row each"));
    // One side removing the file the other changed is the same conflict, said as what it is.
    let start = head(&dir, "main");
    for who in ["keeps", "drops"] {
        branch(&dir, who, &start);
        if who == "keeps" {
            write(&dir, "migrations/0002_marks.sql", &format!("-- marks\n{}", std::fs::read_to_string(dir.join("migrations/0002_marks.sql")).unwrap()));
        } else {
            std::fs::remove_file(dir.join("migrations/0002_marks.sql")).unwrap();
            write(&dir, "schema.sql", SCHEMA);
        }
        commit_all(&dir, who);
    }
    git(&dir, &["switch", "-q", "keeps"]);
    let (ok, out) = run(&dir, &["land"]);
    assert!(ok, "{out}");
    git(&dir, &["switch", "-q", "drops"]);
    let (ok, out) = run(&dir, &["land"]);
    assert!(!ok && out.contains("conflict[E304] migrations/0002_marks.sql"), "{out}");
    assert!(out.contains("this branch (drops): removed it") && out.contains("main: changed it"), "{out}");
}

/// Git's settings for a command the PostgreSQL helper runs.
const GIT_ENV: &[(&str, &str)] = &[
    ("GIT_CONFIG_GLOBAL", "/dev/null"),
    ("GIT_CONFIG_NOSYSTEM", "1"),
    ("GIT_AUTHOR_NAME", "Test"),
    ("GIT_AUTHOR_EMAIL", "test@example.com"),
    ("GIT_COMMITTER_NAME", "Test"),
    ("GIT_COMMITTER_EMAIL", "test@example.com"),
];

const PG_SCHEMA: &str = "CREATE TABLE notes (\n  id BIGINT GENERATED BY DEFAULT AS IDENTITY PRIMARY KEY,\n  owner_id BIGINT NOT NULL,\n  body TEXT NOT NULL,\n  tag TEXT\n);\nCREATE INDEX notes_owner ON notes (owner_id);\n";

#[test]
fn two_branches_of_a_postgres_app_land_with_their_schema_and_migrations() {
    let Some(pg) = Pg::start("land") else { return };
    let run = |dir: &Path, args: &[&str]| pg.kumi_with(dir, args, GIT_ENV);
    let dir = tmp("land-postgres");
    write(&dir, "kumi.toml", "name = \"landing\"\ndatabase = \"postgres\"\n");
    write(&dir, "schema.sql", PG_SCHEMA);
    write(&dir, "migrations/0001_init.sql", PG_SCHEMA);
    write(&dir, ".gitignore", ".kumi/\n");
    let add = add_spec("/notes").replace("VALUES (:owner_id, :body)", "VALUES (:owner_id, :body) RETURNING id");
    script(&dir, "notes/add", &add, &add_body(&nonce()));
    git(&dir, &["init", "-q", "-b", "main"]);
    commit_all(&dir, "the app");
    let (ok, out) = run(&dir, &["test"]);
    assert!(ok, "{out}");
    let start = head(&dir, "main");
    // Each branch adds a table (appending to schema.sql, with a migration numbered 0002)
    // and a script of its own that reads it.
    for (who, table) in [("tags", "tags"), ("labels", "labels")] {
        branch(&dir, who, &start);
        let create = format!(
            "CREATE TABLE {table} (\n  id BIGINT GENERATED BY DEFAULT AS IDENTITY PRIMARY KEY,\n  note_id BIGINT NOT NULL REFERENCES notes (id),\n  name TEXT NOT NULL\n);\nCREATE INDEX {table}_note ON {table} (note_id);\n"
        );
        write(&dir, "schema.sql", &format!("{PG_SCHEMA}{create}"));
        write(&dir, &format!("migrations/0002_add_{table}.sql"), &create);
        let count = count_spec(&format!("/{table}/count"), &format!("SELECT COUNT(*) FROM {table} WHERE note_id = :owner_id"))
            .replace("read = [\"notes\"]", &format!("read = [\"{table}\"]"));
        script(&dir, &format!("{table}/count"), &count, COUNT_BODY);
        let (ok, out) = run(&dir, &["check"]);
        assert!(ok, "{who}: {out}");
        commit_all(&dir, who);
    }
    git(&dir, &["switch", "-q", "tags"]);
    let (ok, out) = run(&dir, &["land"]);
    assert!(ok && !out.contains("settled["), "{out}");
    git(&dir, &["switch", "-q", "labels"]);
    let (ok, out) = run(&dir, &["land"]);
    println!("{out}");
    assert!(ok, "{out}");
    assert!(out.contains("settled[E304] migrations/0003_add_labels.sql: renumbered from 0002_add_labels.sql"), "{out}");
    assert!(out.contains("settled[E302] schema.sql: both sides changed this file in different statements"), "{out}");
    assert_eq!(
        git(&dir, &["ls-tree", "--name-only", "main", "migrations/"]),
        "migrations/0001_init.sql\nmigrations/0002_add_tags.sql\nmigrations/0003_add_labels.sql"
    );
    let schema = git(&dir, &["show", "main:schema.sql"]);
    assert!(
        schema.contains("CREATE TABLE tags") && schema.contains("CREATE TABLE labels") && schema.contains("labels_note") && !schema.contains("<<<<"),
        "{schema}"
    );
    // What landed is an app that passes on the server: the migrations give the schema, and
    // every script's tests run against it.
    git(&dir, &["switch", "-q", "main"]);
    let (ok, out) = run(&dir, &["migrate", "status"]);
    assert!(ok && out.contains("0003_add_labels.sql") && out.contains("give schema.sql"), "{out}");
    let (ok, out) = run(&dir, &["test"]);
    assert!(ok, "{out}");
    // Two branches that change the same table are a conflict here as on SQLite.
    let start = head(&dir, "main");
    for (who, column) in [("pinned", "pinned BOOLEAN"), ("colour", "colour TEXT")] {
        branch(&dir, who, &start);
        let text = std::fs::read_to_string(dir.join("schema.sql")).unwrap().replace("  tag TEXT\n);", &format!("  tag TEXT,\n  {column}\n);"));
        assert!(text.contains(column));
        write(&dir, "schema.sql", &text);
        write(&dir, &format!("migrations/0004_{who}.sql"), &format!("ALTER TABLE notes ADD COLUMN {column};\n"));
        commit_all(&dir, who);
    }
    let (ok, out) = run(&dir, &["land"]);
    assert!(ok, "{out}");
    git(&dir, &["switch", "-q", "pinned"]);
    let moved = head(&dir, "main");
    let (ok, out) = run(&dir, &["land"]);
    assert!(!ok && out.contains("conflict[E302] schema.sql: both sides changed the definition of table notes"), "{out}");
    assert!(out.contains("pinned BOOLEAN") && out.contains("colour TEXT"), "{out}");
    assert_eq!(head(&dir, "main"), moved);
}
