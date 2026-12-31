//! Releases as script hashes: the manifest `kumi build --release` writes, what two of them
//! say a deploy changes, and one script taken back to an older release.
//!
//!   cargo test -p kumi --test release -- --nocapture
use crate::pgkit;
use pgkit::*;
use std::path::{Path, PathBuf};
use std::process::Command;

fn git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_AUTHOR_NAME", "Test")
        .env("GIT_AUTHOR_EMAIL", "test@example.com")
        .env("GIT_COMMITTER_NAME", "Test")
        .env("GIT_COMMITTER_EMAIL", "test@example.com")
        .output()
        .expect("run git");
    assert!(out.status.success(), "git {args:?}: {}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

fn output(dir: &Path, args: &[&str]) -> std::process::Output {
    Command::new(kumi_bin()).args(args).arg("--dir").arg(dir).env("GIT_CONFIG_GLOBAL", "/dev/null").env("GIT_CONFIG_NOSYSTEM", "1").output().expect("run kumi")
}

fn run(dir: &Path, args: &[&str]) -> (bool, String) {
    let out = output(dir, args);
    (out.status.success(), format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr)))
}

const SCHEMA: &str =
    "CREATE TABLE notes (id INTEGER PRIMARY KEY, owner_id INTEGER NOT NULL, body TEXT NOT NULL, tag TEXT);\nCREATE INDEX notes_owner ON notes (owner_id);\n";
const LABELS: &str = "CREATE TABLE labels (id INTEGER PRIMARY KEY, name TEXT NOT NULL);\n";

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

/// A script that counts the caller's notes by `WHERE`, at `route`.
fn count(route: &str, condition: &str, expect: i64) -> String {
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
sql = "SELECT COUNT(*) FROM notes WHERE owner_id = :owner_id{condition}"
args = {{ owner_id = "int" }}
returns = "scalar:int"

[[example]]
name = "counts"
input = {{}}
ok = {{ n = {expect} }}
"#
    )
}

fn count_body(plus: i64) -> String {
    format!("pub fn run(cx: &mut Cx, _input: Input) -> Result<Output, Error> {{\n    Ok(Output {{ n: cx.db.n(cx.actor.id)? + {plus} }})\n}}\n")
}

fn commit(dir: &Path, message: &str) -> String {
    git(dir, &["add", "-A"]);
    git(dir, &["commit", "-q", "-m", message]);
    git(dir, &["rev-parse", "HEAD"])
}

/// `kumi build --release`, with the manifest it wrote copied aside as `<keep>.toml`.
fn release(dir: &Path, keep: &str) -> PathBuf {
    let result = output(dir, &["build", "--release"]);
    let out = String::from_utf8_lossy(&result.stdout);
    assert!(result.status.success(), "{out}{}", String::from_utf8_lossy(&result.stderr));
    // The binary's path is the last line, the manifest's the one before it.
    let lines: Vec<&str> = out.lines().collect();
    let (manifest, binary) = (lines[lines.len() - 2], lines[lines.len() - 1]);
    assert!(binary.ends_with(".kumi/release/relapp") && manifest == format!("{binary}.manifest.toml"), "{out}");
    let kept = tmp(&format!("{keep}.toml"));
    std::fs::copy(manifest, &kept).unwrap();
    kept
}

/// The value of `key` in a manifest: under `[table]` when one is named.
fn value(manifest: &Path, table: &str, key: &str) -> String {
    let t = std::fs::read_to_string(manifest).unwrap().parse::<toml::Table>().unwrap();
    let mut at = &t;
    for part in table.split('.').filter(|p| !p.is_empty()) {
        at = at.get(part).and_then(|v| v.as_table()).unwrap_or_else(|| panic!("no [{table}] in {}", manifest.display()));
    }
    match at.get(key) {
        Some(toml::Value::String(s)) => s.clone(),
        Some(toml::Value::Boolean(b)) => b.to_string(),
        Some(toml::Value::Integer(n)) => n.to_string(),
        _ => String::new(),
    }
}

fn sha(bytes: &[u8]) -> String {
    kumi_rt::sha::hex(&kumi_rt::sha::sha256(bytes))
}

#[test]
fn a_release_is_a_set_of_script_hashes_and_one_script_can_go_back() {
    // Three releases of one app, each built from a commit.
    let dir = tmp("releases");
    write(&dir, "kumi.toml", "name = \"relapp\"\n");
    write(&dir, ".gitignore", ".kumi/\n");
    write(&dir, "schema.sql", SCHEMA);
    write(&dir, "migrations/0001_init.sql", SCHEMA);
    script(&dir, "notes/add", ADD, ADD_BODY);
    script(&dir, "notes/count", &count("/count", "", 0), &count_body(0));
    script(&dir, "admin/tagged", &count("/tagged", " AND tag = 'x'", 0), &count_body(0));
    git(&dir, &["init", "-q", "-b", "main"]);
    let c1 = commit(&dir, "release 1");
    let m1 = release(&dir, "m1");

    // Release 2: one script changed and one added, in one shard. The database is as it was.
    write(&dir, "scripts/notes/count/body.rs", &count_body(1000));
    write(&dir, "scripts/notes/count/spec.toml", &count("/count", "", 1000));
    script(&dir, "notes/mine", &count("/mine", " AND body <> ''", 0), &count_body(0));
    let c2 = commit(&dir, "release 2");
    let m2 = release(&dir, "m2");

    // Release 3: a table added, and the column `admin/tagged` read is gone, so the script reads another.
    let schema3 = format!("{}{LABELS}", SCHEMA.replace(", tag TEXT", ""));
    let migration = format!("ALTER TABLE notes DROP COLUMN tag;\n{LABELS}");
    write(&dir, "schema.sql", &schema3);
    write(&dir, "migrations/0002_labels.sql", &migration);
    write(&dir, "scripts/admin/tagged/spec.toml", &count("/tagged", " AND body = 'x'", 0));
    commit(&dir, "release 3");
    let m3 = release(&dir, "m3");

    // The manifest: every script's files by hash, the shard each was compiled into, the
    // schema and each migration, what built it, and where its sources are.
    let text = std::fs::read_to_string(&m2).unwrap();
    println!("{text}");
    assert_eq!(value(&m2, "scripts.notes/count", "body"), sha(count_body(1000).as_bytes()));
    assert_eq!(value(&m2, "scripts.notes/count", "spec"), sha(count("/count", "", 1000).as_bytes()));
    assert_eq!(value(&m2, "scripts.notes/add", "artifact"), value(&m2, "shards", "notes"));
    assert_ne!(value(&m2, "shards", "notes"), value(&m2, "shards", "admin"));
    assert_eq!((value(&m2, "files", "schema.sql"), value(&m3, "files", "schema.sql")), (sha(SCHEMA.as_bytes()), sha(schema3.as_bytes())));
    assert_eq!((value(&m3, "migrations", "0001_init.sql"), value(&m3, "migrations", "0002_labels.sql")), (sha(SCHEMA.as_bytes()), sha(migration.as_bytes())));
    assert_eq!((value(&m2, "source", "git"), value(&m2, "source", "clean")), (c2.clone(), "true".to_string()));
    // The binary on disk is release 3's by now, and release 3's manifest is the one that names it.
    let on_disk = std::fs::read(dir.join(".kumi/release/relapp")).unwrap();
    assert_eq!((value(&m3, "", "binary_sha256"), value(&m3, "", "binary_bytes")), (sha(&on_disk), on_disk.len().to_string()));
    assert_ne!(value(&m2, "", "binary_sha256"), sha(&on_disk));
    for key in ["cli", "build", "runtime", "rustc", "binary"] {
        assert!(!value(&m2, "", key).is_empty(), "{key} is missing:\n{text}");
    }
    // A shard nothing changed in was not compiled again: its artifact is the same in both releases.
    assert_eq!(value(&m1, "shards", "admin"), value(&m2, "shards", "admin"));
    assert_ne!(value(&m1, "shards", "notes"), value(&m2, "shards", "notes"));
    // Shard libs hash only their own script code, not schema.sql (main.rs and tests hash the schema):
    // so in release 3, `notes` stays cached while `admin` (whose script changed) recompiles.
    assert_eq!(value(&m2, "shards", "notes"), value(&m3, "shards", "notes"));
    assert_ne!(value(&m2, "shards", "admin"), value(&m3, "shards", "admin"));

    // What deploying release 2 over release 1 changes.
    let (ok, out) = run(&dir, &["release", "diff", m1.to_str().unwrap(), m2.to_str().unwrap()]);
    println!("{out}");
    assert!(ok, "{out}");
    assert!(out.contains(&format!("kumi release diff: relapp · {} → {}", &c1[..10], &c2[..10])), "{out}");
    assert!(out.contains("1 script changed: notes/count (spec, body)") && out.contains("1 script added: notes/mine") && !out.contains("removed"), "{out}");
    assert!(out.contains("database: unchanged (same schema.sql, same migrations)"), "{out}");
    assert!(out.contains("shards compiled anew: 1 of 2 (notes)"), "{out}");
    // Release 3 over release 2 changes the database, and says so apart from the scripts.
    let (ok, out) = run(&dir, &["release", "diff", m2.to_str().unwrap(), m3.to_str().unwrap()]);
    println!("{out}");
    assert!(ok && out.contains("1 script changed: admin/tagged (spec)"), "{out}");
    assert!(
        out.contains("database: CHANGES · schema.sql changed · 1 migration added (0002_labels.sql)") && out.contains("shards compiled anew: 1 of 2 (admin)"),
        "{out}"
    );
    // Backwards it is a script removed and a migration gone; with itself, nothing.
    let (_, out) = run(&dir, &["release", "diff", m2.to_str().unwrap(), m1.to_str().unwrap()]);
    assert!(out.contains("1 script removed: notes/mine") && out.contains("database: unchanged"), "{out}");
    let (_, out) = run(&dir, &["release", "diff", m3.to_str().unwrap(), m2.to_str().unwrap()]);
    assert!(out.contains("1 migration REMOVED (0002_labels.sql)"), "{out}");
    let (ok, out) = run(&dir, &["release", "diff", m2.to_str().unwrap(), m2.to_str().unwrap()]);
    assert!(ok && out.contains("the two releases are the same code"), "{out}");
    // As data.
    let (ok, out) = run(&dir, &["release", "diff", m2.to_str().unwrap(), m3.to_str().unwrap(), "--json"]);
    let json = kumi_rt::json::parse(out.trim()).unwrap_or_else(|e| panic!("{e}: {out}"));
    assert!(ok && json.get("database_changes") == Some(&kumi_rt::json::Json::Bool(true)), "{out}");
    assert!(
        out.contains(r#""scripts_changed":[{"script":"admin/tagged","parts":["spec"]}]"#) && out.contains(r#""migrations_added":["0002_labels.sql"]"#),
        "{out}"
    );

    // Release 2 with `notes/count` as it was in release 1. The checkout is on release 3 and stays there.
    let head = git(&dir, &["rev-parse", "HEAD"]);
    let (ok, out) = run(&dir, &["release", "rollback", m2.to_str().unwrap(), "--script", "notes/count", "--to", m1.to_str().unwrap()]);
    println!("{out}");
    assert!(ok, "{out}");
    assert!(
        out.contains(&format!("release {} with `notes/count` as it was in {}", &c2[..10], &c1[..10])) && out.contains("1 of 2 shards compiled anew (notes)"),
        "{out}"
    );
    assert_eq!((git(&dir, &["rev-parse", "HEAD"]), git(&dir, &["status", "--porcelain"])), (head, String::new()));
    let binary = dir.join(".kumi/rollback/relapp");
    let rolled = dir.join(".kumi/rollback/relapp.manifest.toml");
    assert!(out.contains(&binary.display().to_string()) && out.contains(&rolled.display().to_string()), "{out}");
    // Its manifest differs from release 2's in that one script, and has the script as release 1 had it.
    let (_, out) = run(&dir, &["release", "diff", m2.to_str().unwrap(), rolled.to_str().unwrap()]);
    assert!(
        out.contains("1 script changed: notes/count (spec, body)") && out.contains("database: unchanged") && !out.contains("added") && !out.contains("removed"),
        "{out}"
    );
    assert_eq!(value(&rolled, "scripts.notes/count", "body"), value(&m1, "scripts.notes/count", "body"));
    assert_eq!((value(&rolled, "source", "git"), value(&rolled, "overrides", "notes/count")), (c2.clone(), c1.clone()));
    // And the binary is that: release 2's schema and scripts, the old count.
    let db = tmp("rolled.db");
    let server = Server::start(&binary, db.to_str().unwrap(), "rolled", &[]).unwrap();
    assert_eq!(request(&server.addr, "POST", "/notes", &[JSON, ADA], r#"{"body":"one"}"#).0, 200);
    let (status, _, body) = request(&server.addr, "POST", "/count", &[JSON, ADA], "{}");
    assert!(status == 200 && body.contains(r#""n":1"#) && !body.contains("1001"), "{body}");
    let (status, _, body) = request(&server.addr, "POST", "/mine", &[JSON, ADA], "{}");
    assert!(status == 200 && body.contains(r#""n":1"#), "release 2's new script is in it: {body}");
    drop(server);
    // A script already taken back stays taken back when another one goes: the second rollback builds on the first.
    let (ok, out) = run(&dir, &["release", "rollback", rolled.to_str().unwrap(), "--script", "notes/count", "--to", m1.to_str().unwrap()]);
    assert!(ok && out.contains("is the same in both releases; nothing to build"), "{out}");

    // Refused: release 1's `admin/tagged` reads a column release 3 no longer has.
    let before = std::fs::read(&binary).unwrap();
    let (ok, out) = run(&dir, &["release", "rollback", m3.to_str().unwrap(), "--script", "admin/tagged", "--to", m1.to_str().unwrap()]);
    println!("{out}");
    assert!(!ok, "{out}");
    assert!(out.contains("error[E320] `admin/tagged` as it was in the older release no longer passes in this one"), "{out}");
    assert!(out.contains("[E101] scripts/admin/tagged/spec.toml") && out.contains("no such column: tag"), "{out}");
    assert!(out.contains("fix: the app has moved on under it"), "{out}");
    assert_eq!(std::fs::read(&binary).unwrap(), before, "a refused rollback builds nothing");
    // Refused: a script the older release did not have, and one this release does not have.
    let (ok, out) = run(&dir, &["release", "rollback", m2.to_str().unwrap(), "--script", "notes/mine", "--to", m1.to_str().unwrap()]);
    assert!(!ok && out.contains("error[E321] the older release has no script `notes/mine`"), "{out}");
    let (ok, out) = run(&dir, &["release", "rollback", m1.to_str().unwrap(), "--script", "notes/mine", "--to", m2.to_str().unwrap()]);
    assert!(!ok && out.contains("error[E321] the release has no script `notes/mine`"), "{out}");

    // A release built with something not committed says so, and cannot be rebuilt from git.
    write(&dir, "scripts/notes/count/body.rs", &count_body(7));
    write(&dir, "scripts/notes/count/spec.toml", &count("/count", "", 7));
    let dirty = release(&dir, "dirty");
    assert_eq!(value(&dirty, "source", "clean"), "false");
    let (_, out) = run(&dir, &["release", "diff", m3.to_str().unwrap(), dirty.to_str().unwrap()]);
    assert!(out.contains("+ uncommitted changes") && out.contains("1 script changed: notes/count (spec, body)"), "{out}");
    let (ok, out) = run(&dir, &["release", "rollback", dirty.to_str().unwrap(), "--script", "notes/count", "--to", m1.to_str().unwrap()]);
    assert!(!ok && out.contains("error[E321]") && out.contains("with changes that were not committed"), "{out}");
    // Not a manifest, and a command that is not one.
    let (ok, out) = run(&dir, &["release", "diff", dir.join("kumi.toml").to_str().unwrap(), m1.to_str().unwrap()]);
    assert!(!ok && out.contains("not a release manifest"), "{out}");
    let (ok, out) = run(&dir, &["release", "rollback", m2.to_str().unwrap()]);
    assert!(!ok && out.contains("usage: kumi release diff"), "{out}");
    // A build that is not a release writes no manifest.
    let (ok, out) = run(&dir, &["build"]);
    assert!(ok && !out.contains("manifest") && !dir.join(".kumi/dev/relapp.manifest.toml").exists(), "{out}");
    for f in [m1, m2, m3, dirty, db] {
        let _ = std::fs::remove_file(f);
    }
}
