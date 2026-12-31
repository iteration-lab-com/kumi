//! Review findings about `kumi land`. A test without `#[ignore]` is the reproduction of a
//! finding that is fixed, kept so it stays fixed. An ignored one still fails today; remove
//! its `//!
//!   cargo test -p kumi --test review2_land -- --ignored --nocapture
use crate::pgkit;
use pgkit::*;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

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

fn nonce() -> String {
    format!("{}_{}", std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos())
}

const SCHEMA: &str =
    "CREATE TABLE notes (id INTEGER PRIMARY KEY, owner_id INTEGER NOT NULL, body TEXT NOT NULL, tag TEXT);\nCREATE INDEX notes_owner ON notes (owner_id);\n";

const ADD_SPEC: &str = r#"kind = "action"
route = "POST /g0/notes"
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

fn add_body(mark: &str, id: &str) -> String {
    format!(
        "// {mark}\npub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {{\n    let id = cx.db.insert(cx.actor.id, &input.body)?;\n    Ok(Output {{ id: {id} }})\n}}\n"
    )
}

/// A repository on `main`: one script, a schema with its first migration, a seed.
fn repo(name: &str) -> PathBuf {
    let dir = tmp(name);
    write(&dir, "kumi.toml", "name = \"landing\"\nseed = \"seed.sql\"\n");
    write(&dir, "schema.sql", SCHEMA);
    write(&dir, "migrations/0001_init.sql", SCHEMA);
    write(&dir, "seed.sql", "INSERT INTO notes (owner_id, body) VALUES (1, 'first');\n");
    write(&dir, ".gitignore", ".kumi/\n");
    script(&dir, "g0/add", ADD_SPEC, &add_body(&nonce(), "id"));
    git(&dir, &["init", "-q", "-b", "main"]);
    commit_all(&dir, "the app");
    dir
}

fn commit_all(dir: &Path, message: &str) {
    git(dir, &["add", "-A"]);
    git(dir, &["commit", "-q", "-m", message]);
}

/// The migrations `main` holds: name and text.
fn migrations(dir: &Path) -> Vec<(String, String)> {
    git(dir, &["ls-tree", "-r", "--name-only", "main", "migrations/"]).lines().map(|p| (p.to_string(), git(dir, &["show", &format!("main:{p}")]))).collect()
}

/// Steps: the branch adds `0002_fix.sql` (an UPDATE of rows) and `0003_fix.sql` (a new column);
/// meanwhile `main` gains `0002_tags.sql`. Landing renumbers the branch's two files to 0003 and
/// 0004. Because both are called `fix`, the first one's new name is the second one's old name:
/// `merge` puts 0002's text at `0003_fix.sql` and then, moving the second file, removes
/// `0003_fix.sql` again. The landing prints two `settled[E304]` lines and "ok", and the UPDATE
/// is in no migration on `main`: `kumi check` cannot notice, the schema still adds up.
#[test]
fn renumbering_keeps_every_migration_of_the_branch() {
    let dir = repo("review2-renumber");
    git(&dir, &["switch", "-q", "-c", "work"]);
    write(&dir, "schema.sql", &SCHEMA.replace("tag TEXT);", "tag TEXT, pinned INTEGER DEFAULT 0);"));
    write(&dir, "migrations/0002_fix.sql", "UPDATE notes SET tag = 'none' WHERE tag IS NULL;\n");
    write(&dir, "migrations/0003_fix.sql", "ALTER TABLE notes ADD COLUMN pinned INTEGER DEFAULT 0;\n");
    commit_all(&dir, "two fixes");
    git(&dir, &["switch", "-q", "main"]);
    let tags = "CREATE TABLE tags (id INTEGER PRIMARY KEY, name TEXT NOT NULL);\n";
    write(&dir, "schema.sql", &format!("{SCHEMA}{tags}"));
    write(&dir, "migrations/0002_tags.sql", tags);
    commit_all(&dir, "tags");
    git(&dir, &["switch", "-q", "work"]);
    let (ok, out) = run(&dir, &["land"]);
    let landed = migrations(&dir);
    let names: Vec<&str> = landed.iter().map(|(n, _)| n.as_str()).collect();
    // Either the landing is refused, or both of the branch's migrations are on main.
    assert!(
        !ok || landed.iter().any(|(_, text)| text.contains("UPDATE notes SET tag")),
        "the landing said ok and the branch's first migration (the UPDATE) is gone; main has {names:?}\n{out}"
    );
}

/// Steps: the same migration file (same name, same bytes, an UPDATE that is not safe to run
/// twice) reaches both sides, for example by `git cherry-pick`. `renumber` sees a name the
/// target already has and gives the branch's copy the next number, so `main` ends with
/// `0002_bang.sql` and `0003_bang.sql`, identical, and every database runs the UPDATE twice.
#[test]
fn a_migration_both_sides_have_lands_once() {
    let dir = repo("review2-twice");
    let bang = "UPDATE notes SET body = body || '!';\n";
    git(&dir, &["switch", "-q", "-c", "work"]);
    write(&dir, "migrations/0002_bang.sql", bang);
    commit_all(&dir, "bang");
    git(&dir, &["switch", "-q", "main"]);
    write(&dir, "migrations/0002_bang.sql", bang);
    commit_all(&dir, "bang, picked");
    git(&dir, &["switch", "-q", "work"]);
    let (ok, out) = run(&dir, &["land"]);
    let copies = migrations(&dir).iter().filter(|(_, text)| text.contains("body || '!'")).count();
    assert!(!ok || copies == 1, "the landing said ok and main runs the same UPDATE in {copies} migrations\n{out}");
}

/// Steps: both sides edit the same statement of the seed file, differently. Git reports a
/// conflict. `merge_statements` used to keep the target's version and append the branch's as
/// if it were new, reported as `settled[E302] ... both sides changed this file in different
/// statements`: the seed then inserted the row twice, and nothing checks a seed for that (the
/// row has no id of its own). Now a statement that is gone on both sides while each side has
/// a new one of its own is a conflict, `E302`, that names both statements.
#[test]
fn a_seed_statement_edited_on_both_sides_is_a_conflict() {
    let dir = repo("review2-seed");
    git(&dir, &["switch", "-q", "-c", "work"]);
    write(&dir, "seed.sql", "INSERT INTO notes (owner_id, body) VALUES (1, 'first, as the branch has it');\n");
    commit_all(&dir, "seed, branch");
    git(&dir, &["switch", "-q", "main"]);
    write(&dir, "seed.sql", "INSERT INTO notes (owner_id, body) VALUES (1, 'first, as main has it');\n");
    commit_all(&dir, "seed, main");
    let before = git(&dir, &["rev-parse", "main"]);
    git(&dir, &["switch", "-q", "work"]);
    let (ok, out) = run(&dir, &["land"]);
    assert!(!ok, "one seed row edited two ways cannot land:\n{out}");
    assert!(out.contains("conflict[E302] seed.sql"), "{out}");
    // Both statements are named, each under its side, and the way out is said.
    assert!(out.contains("this branch (work): INSERT INTO notes (owner_id, body) VALUES (1, 'first, as the branch has it')"), "{out}");
    assert!(out.contains("main: INSERT INTO notes (owner_id, body) VALUES (1, 'first, as main has it')"), "{out}");
    assert!(out.contains("land one side and bring the other up to it by hand"), "{out}");
    assert_eq!(git(&dir, &["rev-parse", "main"]), before, "the target did not move");

    // Statements both sides only added are still combined, as before.
    git(&dir, &["switch", "-q", "main"]);
    git(&dir, &["branch", "-q", "-D", "work"]);
    git(&dir, &["switch", "-q", "-c", "more"]);
    let base = "INSERT INTO notes (owner_id, body) VALUES (1, 'first, as main has it');\n";
    write(&dir, "seed.sql", &format!("{base}INSERT INTO notes (owner_id, body) VALUES (2, 'from the branch');\n"));
    commit_all(&dir, "seed, one more on the branch");
    git(&dir, &["switch", "-q", "main"]);
    write(&dir, "seed.sql", &format!("{base}INSERT INTO notes (owner_id, body) VALUES (3, 'from main');\n"));
    commit_all(&dir, "seed, one more on main");
    git(&dir, &["switch", "-q", "more"]);
    let (ok, out) = run(&dir, &["land"]);
    assert!(ok && out.contains("settled[E302] seed.sql"), "{out}");
    assert_eq!(git(&dir, &["show", "main:seed.sql"]).matches("INSERT INTO notes").count(), 3, "{out}");
}

/// Steps (takes about 40 s): branch `a` breaks a script so that its example fails. Its
/// landing is stopped (Ctrl-Z, a laptop lid, a container that is paused) right after it has
/// written its merged tree into the verification checkout, for longer than 30 s. The
/// turn used to be a folder that counted as abandoned once its modification time was 30 s
/// old: `kumi land --check` from another worktree then removed it, took the turn and wrote
/// ITS merged tree into the shared verification checkout. Resumed, the first landing compiled
/// and tested the files it found there (the other branch's), printed "verified", and moved
/// `main` to its own commit: a tree that was never verified and whose test fails. The turn is
/// now a file lock the kernel keeps for a stopped process and frees for a dead one, so the
/// second landing waits, and the first verifies its own files and is refused.
#[test]
fn a_landing_that_was_suspended_does_not_land_what_it_did_not_verify() {
    let dir = repo("review2-turn");
    let other = tmpkit::own(dir.with_file_name(format!("{}-b", dir.file_name().unwrap().to_string_lossy())));
    let _ = std::fs::remove_dir_all(&other);
    // What is on main has been tested, as it would have been by whoever landed it.
    let (ok, out) = run(&dir, &["test"]);
    assert!(ok, "{out}");
    git(&dir, &["switch", "-q", "-c", "a"]);
    script(&dir, "g0/add", ADD_SPEC, &add_body(&nonce(), "id + 41"));
    commit_all(&dir, "a: the wrong id");
    git(&dir, &["worktree", "add", "-q", other.to_str().unwrap(), "-b", "b", "main"]);
    write(&other, "static/b.txt", "b\n");
    commit_all(&other, "b");

    let first = git_env(Command::new(kumi_bin()).args(["land", "--dir"]).arg(&dir)).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().expect("run kumi");
    // Stop it once it has written its merged tree into the verification checkout (so it holds
    // the turn and is about to read those files back).
    let written = || {
        std::fs::read_dir(dir.join(".git/kumi-land")).ok().into_iter().flatten().flatten().any(|e| {
            e.path().join("turn").is_file() && std::fs::read_to_string(e.path().join("app/scripts/g0/add/body.rs")).is_ok_and(|b| b.contains("id + 41"))
        })
    };
    let until = std::time::Instant::now() + std::time::Duration::from_secs(30);
    while !written() {
        assert!(std::time::Instant::now() < until, "the first landing never took its turn");
        std::thread::sleep(std::time::Duration::from_micros(200));
    }
    let signal = |s: &str| assert!(Command::new("kill").args([s, &first.id().to_string()]).status().unwrap().success());
    signal("-STOP");
    std::thread::sleep(std::time::Duration::from_secs(32));
    let mut second = git_env(Command::new(kumi_bin()).args(["land", "--check", "--dir"]).arg(&other))
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("run kumi");
    // The second landing waits for the turn for as long as the first one is stopped.
    std::thread::sleep(std::time::Duration::from_secs(2));
    let waited = second.try_wait().unwrap().is_none();
    signal("-CONT");
    let done = first.wait_with_output().unwrap();
    let out_a = format!("{}{}", String::from_utf8_lossy(&done.stdout), String::from_utf8_lossy(&done.stderr));
    let done_b = second.wait_with_output().unwrap();
    let (ok_b, out_b) = (done_b.status.success(), format!("{}{}", String::from_utf8_lossy(&done_b.stdout), String::from_utf8_lossy(&done_b.stderr)));
    let _ = std::fs::remove_dir_all(&other);
    let on_main = git(&dir, &["show", "main:scripts/g0/add/body.rs"]);
    assert!(
        !on_main.contains("id + 41"),
        "main now holds the script whose example fails.\nsecond landing (--check, ok={ok_b}):\n{out_b}\nfirst landing (exit {:?}):\n{out_a}",
        done.status.code()
    );
    assert!(waited, "the second landing did not wait for the first one's turn:\n{out_b}");
    assert!(!done.status.success(), "the first landing's example fails, so it is refused:\n{out_a}");
    assert!(ok_b, "the second landing, of a branch that is fine, is checked once the first is done:\n{out_b}");
}

/// Steps: a landing is stopped while it verifies, and one file of its checkout
/// (`.git/kumi-land/<target>/app`) is changed behind its back, as another program or a
/// second landing that got past the turn would. The tests still pass, so the landing used to
/// go through, with "verified" said about files that are not the ones landed. Before the
/// commit is made the checkout is now compared with the merged tree once more: `E307`.
#[test]
fn files_changed_under_a_landing_while_it_verifies_are_not_landed() {
    let dir = repo("review2-swap");
    let (ok, out) = run(&dir, &["test"]);
    assert!(ok, "{out}");
    git(&dir, &["switch", "-q", "-c", "a"]);
    // A changed script, so that verifying takes long enough to be stopped in.
    script(&dir, "g0/add", ADD_SPEC, &add_body(&nonce(), "id"));
    write(&dir, "static/a.txt", "as committed\n");
    commit_all(&dir, "a");
    let before = git(&dir, &["rev-parse", "main"]);
    let first = git_env(Command::new(kumi_bin()).args(["land", "--dir"]).arg(&dir)).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().expect("run kumi");
    // The checkout is written and verifying has begun (the compiler's folder is there).
    let app = || {
        std::fs::read_dir(dir.join(".git/kumi-land"))
            .ok()
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.path().join("app"))
            .find(|app| app.join(".kumi").is_dir() && std::fs::read_to_string(app.join("static/a.txt")).is_ok_and(|t| t == "as committed\n"))
    };
    let until = std::time::Instant::now() + std::time::Duration::from_secs(30);
    let app = loop {
        if let Some(app) = app() {
            break app;
        }
        assert!(std::time::Instant::now() < until, "the landing never began to verify");
        std::thread::sleep(std::time::Duration::from_micros(200));
    };
    let signal = |s: &str| assert!(Command::new("kill").args([s, &first.id().to_string()]).status().unwrap().success());
    signal("-STOP");
    std::fs::write(app.join("static/a.txt"), "changed behind the landing's back\n").unwrap();
    signal("-CONT");
    let done = first.wait_with_output().unwrap();
    let out = format!("{}{}", String::from_utf8_lossy(&done.stdout), String::from_utf8_lossy(&done.stderr));
    assert!(!done.status.success(), "{out}");
    assert!(out.contains("conflict[E307] main") && out.contains("static/a.txt") && out.contains("was not moved"), "{out}");
    assert_eq!(git(&dir, &["rev-parse", "main"]), before, "the target did not move");
    // Landing again writes the checkout anew and goes through.
    let (ok, out) = run(&dir, &["land"]);
    assert!(ok && out.contains("kumi land: ok"), "{out}");
    assert_eq!(git(&dir, &["show", "main:static/a.txt"]), "as committed");
}

#[test]
fn parallel_branches_using_drop_in_fragments_land_without_conflict() {
    let dir = repo("review2-dropins");
    // Branch A adds schema/a.sql, invariants/a.toml, seed/01_a.sql, helpers/a.rs
    git(&dir, &["switch", "-q", "-c", "branch-a"]);
    write(&dir, "schema/a.sql", "CREATE TABLE items_a (id INTEGER PRIMARY KEY, name TEXT NOT NULL);\n");
    write(&dir, "migrations/0002_a.sql", "CREATE TABLE items_a (id INTEGER PRIMARY KEY, name TEXT NOT NULL);\n");
    write(&dir, "invariants/a.toml", "name = \"items a named\"\nsql = \"SELECT COUNT(*) FROM items_a WHERE name = ''\"\nis = 0\n");
    write(&dir, "seed/01_a.sql", "INSERT INTO items_a (id, name) VALUES (1, 'alpha');\n");
    write(&dir, "helpers/a.rs", "pub fn a() -> i64 { 1 }\n");
    commit_all(&dir, "branch a dropins");

    // Branch B (from main) adds schema/b.sql, invariants/b.toml, seed/02_b.sql, helpers/b.rs
    git(&dir, &["switch", "-q", "main"]);
    git(&dir, &["switch", "-q", "-c", "branch-b"]);
    write(&dir, "schema/b.sql", "CREATE TABLE items_b (id INTEGER PRIMARY KEY, label TEXT NOT NULL);\n");
    write(&dir, "migrations/0002_b.sql", "CREATE TABLE items_b (id INTEGER PRIMARY KEY, label TEXT NOT NULL);\n");
    write(&dir, "invariants/b.toml", "name = \"items b labeled\"\nsql = \"SELECT COUNT(*) FROM items_b WHERE label = ''\"\nis = 0\n");
    write(&dir, "seed/02_b.sql", "INSERT INTO items_b (id, label) VALUES (1, 'beta');\n");
    write(&dir, "helpers/b.rs", "pub fn b() -> i64 { 2 }\n");
    commit_all(&dir, "branch b dropins");

    // Land A first, then B: zero conflict, migration renumbered, both drop-in sets preserved on main!
    git(&dir, &["switch", "-q", "branch-a"]);
    let (ok, out) = run(&dir, &["land"]);
    assert!(ok && out.contains("kumi land: ok"), "{out}");

    git(&dir, &["switch", "-q", "branch-b"]);
    let (ok, out) = run(&dir, &["land"]);
    assert!(ok && out.contains("kumi land: ok"), "{out}");
    assert!(git(&dir, &["show", "main:invariants/a.toml"]).contains("items a named"));
    assert!(git(&dir, &["show", "main:invariants/b.toml"]).contains("items b labeled"));
    assert!(git(&dir, &["show", "main:seed/01_a.sql"]).contains("alpha"));
    assert!(git(&dir, &["show", "main:seed/02_b.sql"]).contains("beta"));

    // Uncommitted drop-in files are caught by E300.
    git(&dir, &["switch", "-q", "-c", "branch-loose", "main"]);
    write(&dir, "helpers/committed.rs", "pub fn c() -> i64 { 3 }\n");
    commit_all(&dir, "c");
    write(&dir, "invariants/untracked.toml", "name = \"x\"\nsql = \"SELECT 0\"\nis = 0\n");
    let (ok, out) = run(&dir, &["land", "--check"]);
    assert!(!ok && out.contains("E300") && out.contains("invariants/untracked.toml"), "{out}");
    std::fs::remove_file(dir.join("invariants/untracked.toml")).unwrap();

    // Duplicate invariant name across two branches is refused on land.
    write(&dir, "invariants/dup_b.toml", "name = \"items b labeled\"\nsql = \"SELECT COUNT(*) FROM items_b WHERE label = ''\"\nis = 0\n");
    commit_all(&dir, "dup invariant");
    let (ok, out) = run(&dir, &["land", "--check"]);
    assert!(!ok && out.contains("E002") && out.contains("items b labeled"), "{out}");
}
