//! The build cache never remembers a result under the key of other inputs than it came from.
//!
//! - A script body or a static file saved while the compiler runs: the artifact holds what was
//!   hashed, whatever is in the checkout by the time the compiler reads.
//! - The binary `kumi build` hands out is a copy: changing it does not change the cache.
//! - Results remembered from PostgreSQL belong to one server at one version, and a passing
//!   migration check to one kind of database.
//!
//!   cargo test -p kumi --test cache -- --nocapture
mod pgkit;
mod tmpkit;
use pgkit::*;
use std::path::{Path, PathBuf};
use std::process::Command;

/// A cache of this test's own, so that nothing it builds was built before. The slow part of
/// a new cache (SQLite, a minute) is borrowed from the cache the tests otherwise use.
fn private_cache(name: &str) -> PathBuf {
    let dir = tmp(name);
    std::fs::create_dir_all(&dir).unwrap();
    let ambient =
        std::env::var_os("KUMI_CACHE").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(std::env::var("HOME").unwrap_or_default()).join(".cache/kumi"));
    if ambient.join("deps").is_dir() {
        std::os::unix::fs::symlink(ambient.join("deps").canonicalize().unwrap(), dir.join("deps")).unwrap();
    }
    dir
}

/// A folder holding a `rustc` that, when asked to compile the crate `crate_name`, first runs
/// `before` (shell) and then the real compiler. Returns the PATH to run `kumi` with.
fn rustc_that_first(name: &str, crate_name: &str, before: &str) -> (PathBuf, String) {
    let dir = tmp(name);
    std::fs::create_dir_all(&dir).unwrap();
    let real = String::from_utf8(Command::new("sh").args(["-c", "command -v rustc"]).output().unwrap().stdout).unwrap().trim().to_string();
    assert!(!real.is_empty(), "no rustc on PATH");
    let text = format!("#!/bin/sh\ncase \" $* \" in\n  *\" --crate-name {crate_name} \"*) {before} ;;\nesac\nexec \"{real}\" \"$@\"\n");
    std::fs::write(dir.join("rustc"), text).unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(dir.join("rustc"), std::fs::Permissions::from_mode(0o755)).unwrap();
    let path = format!("{}:{}", dir.display(), std::env::var("PATH").unwrap_or_default());
    (dir, path)
}

fn run(dir: &Path, args: &[&str], env: &[(&str, &str)]) -> (bool, String) {
    let mut cmd = Command::new(kumi_bin());
    cmd.args(args).arg("--dir").arg(dir);
    for (k, v) in env {
        cmd.env(k, v);
    }
    let out = cmd.output().expect("run kumi");
    (out.status.success(), format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr)))
}

const BODY: &str = "scripts/notes/answer/body.rs";
const WRONG: &str = "pub fn run(_cx: &mut Cx, _input: Input) -> Result<Output, Error> {\n    Ok(Output { n: 1 })\n}\n";
const RIGHT: &str = "pub fn run(_cx: &mut Cx, _input: Input) -> Result<Output, Error> {\n    Ok(Output { n: 2 })\n}\n";

/// One script whose example expects 2, and one static file.
fn app(name: &str) -> PathBuf {
    let dir = tmp(name);
    write(&dir, "kumi.toml", "name = \"cachetest\"\n");
    write(&dir, "schema.sql", "CREATE TABLE notes (id INTEGER PRIMARY KEY, body TEXT NOT NULL);\n");
    write(&dir, "static/app.css", "/* STATIC-ONE */\n");
    script(
        &dir,
        "notes/answer",
        "kind = \"action\"\nroute = \"POST /answer\"\nactor = \"public\"\n\n[input]\n\n[output]\nn = \"int\"\n\n[effects]\n\n[[example]]\nname = \"answers two\"\ninput = {}\nok = { n = 2 }\n",
        WRONG,
    );
    dir
}

#[test]
fn a_body_saved_while_the_compiler_runs_is_not_remembered_under_the_old_bodys_key() {
    let dir = app("cache-body");
    let cache = private_cache("cache-body-cache");
    let cache_s = cache.to_str().unwrap().to_string();
    // The checkout holds the wrong body when `kumi test` starts and hashes it. While the
    // compiler is on its way to the shard, someone saves the right one.
    write(&dir, "right.rs", RIGHT);
    let swap = format!("cp '{}' '{}'", dir.join("right.rs").display(), dir.join(BODY).display());
    let (wrapper, path) = rustc_that_first("cache-body-rustc", "shard_notes", &swap);
    let (ok, out) = run(&dir, &["test"], &[("KUMI_CACHE", &cache_s), ("PATH", &path)]);
    assert_eq!(std::fs::read_to_string(dir.join(BODY)).unwrap(), RIGHT, "the body was not swapped during the build: the test did not test anything");
    // What was hashed is what was compiled and run: the wrong body, whose example fails.
    assert!(!ok && out.contains("answers two") && out.contains("the script gave 1"), "the run must judge the body it hashed:\n{out}");

    // Back to the wrong body, as after a revert or on another branch. Nothing may say it passes.
    write(&dir, BODY, WRONG);
    let (ok, out) = run(&dir, &["test"], &[("KUMI_CACHE", &cache_s)]);
    assert!(!ok && out.contains("the script gave 1"), "a pass was remembered for a body that fails:\n{out}");
    // And the right body is judged on its own: compiled, run, passing.
    write(&dir, BODY, RIGHT);
    let (ok, out) = run(&dir, &["test"], &[("KUMI_CACHE", &cache_s)]);
    assert!(ok && out.contains("2 tests passed (1 shards run, 0 unchanged)"), "{out}");
    let (ok, out) = run(&dir, &["test"], &[("KUMI_CACHE", &cache_s)]);
    assert!(ok && out.contains("(0 shards run, 1 unchanged)"), "{out}");
    // Messages still name the file in the checkout, not the copy the compiler read.
    write(&dir, BODY, "pub fn run(_cx: &mut Cx, _input: Input) -> Result<Output, Error> {\n    Ok(Output { n: \"two\" })\n}\n");
    let (ok, out) = run(&dir, &["check"], &[("KUMI_CACHE", &cache_s)]);
    assert!(!ok && out.contains("./scripts/notes/answer/body.rs:2") && !out.contains(&cache_s), "{out}");
    for d in [dir, cache, wrapper] {
        let _ = std::fs::remove_dir_all(d);
    }
}

fn holds(binary: &Path, marker: &str) -> bool {
    let bytes = std::fs::read(binary).unwrap();
    bytes.windows(marker.len()).any(|w| w == marker.as_bytes())
}

#[test]
fn a_static_file_saved_while_the_compiler_runs_and_a_binary_changed_in_place() {
    let dir = app("cache-static");
    write(&dir, BODY, RIGHT);
    let cache = private_cache("cache-static-cache");
    let cache_s = cache.to_str().unwrap().to_string();
    let css = dir.join("static/app.css");
    write(&dir, "two.css", "/* STATIC-TWO */\n");
    let swap = format!("cp '{}' '{}'", dir.join("two.css").display(), css.display());
    let (wrapper, path) = rustc_that_first("cache-static-rustc", "cachetest", &swap);
    let (ok, out) = run(&dir, &["build"], &[("KUMI_CACHE", &cache_s), ("PATH", &path)]);
    assert!(ok, "{out}");
    assert!(std::fs::read_to_string(&css).unwrap().contains("STATIC-TWO"), "the file was not swapped during the build");
    let binary = dir.join(".kumi/dev/cachetest");
    // The binary serves the bytes that were hashed.
    assert!(holds(&binary, "STATIC-ONE") && !holds(&binary, "STATIC-TWO"), "the binary holds a file other than the one its key was made from");
    // With the first file back, the build under that key is still the one with the first file.
    write(&dir, "static/app.css", "/* STATIC-ONE */\n");
    let (ok, out) = run(&dir, &["build"], &[("KUMI_CACHE", &cache_s)]);
    assert!(ok && holds(&binary, "STATIC-ONE") && !holds(&binary, "STATIC-TWO"), "{out}");

    // A tool changes the binary where it lies (a packer, strip). The cache is not what it changed:
    // the next build puts the real one back, and another checkout of the same code gets the real one.
    let pristine = std::fs::read(&binary).unwrap();
    std::fs::write(&binary, [&pristine[..], b"PATCHED-IN-PLACE"].concat()).unwrap();
    let other = app("cache-static-other");
    write(&other, BODY, RIGHT);
    let (ok, out) = run(&other, &["build"], &[("KUMI_CACHE", &cache_s)]);
    assert!(ok && out.contains("0 units compiled"), "the second checkout should reuse the artifact:\n{out}");
    assert!(std::fs::read(other.join(".kumi/dev/cachetest")).unwrap() == pristine, "the cached binary was changed through the copy in a checkout");
    let (ok, _) = run(&dir, &["build"], &[("KUMI_CACHE", &cache_s)]);
    assert!(ok && std::fs::read(&binary).unwrap() == pristine, "a build must hand out the artifact, not what was left in its place");
    for d in [dir, other, cache, wrapper] {
        let _ = std::fs::remove_dir_all(d);
    }
}

// ---------------------------------------------------------------- PostgreSQL

/// An app whose SQL both databases accept, with one migration.
fn portable_app(name: &str, database: &str) -> PathBuf {
    let dir = tmp(name);
    write(&dir, "kumi.toml", &format!("name = \"portable\"\ndatabase = \"{database}\"\n"));
    // `INT` here and `INTEGER` in the migration: one type to PostgreSQL, two spellings to SQLite,
    // which keeps a column's type as the text it was declared with.
    write(&dir, "schema.sql", "CREATE TABLE things (id BIGINT PRIMARY KEY, n INT);\n");
    write(&dir, "migrations/0001_init.sql", "CREATE TABLE things (id BIGINT PRIMARY KEY, n INTEGER);\n");
    script(
        &dir,
        "things/count",
        "kind = \"page\"\nroute = \"GET /count\"\nactor = \"public\"\n\n[input]\n\n[output]\nn = \"int\"\n\n[effects]\nread = [\"things\"]\n\n[query.n]\nsql = \"SELECT COUNT(*) FROM things\"\nreturns = \"scalar:int\"\nallow_scan = true\n\n[[example]]\nname = \"counts\"\ninput = {}\nok = { n = 0 }\n",
        "pub fn run(cx: &mut Cx, _input: Input) -> Result<Output, Error> {\n    Ok(Output { n: cx.db.n()? })\n}\n",
    );
    write(&dir, "scripts/things/count/view.html", "<p>{{ n }}</p>\n");
    dir
}

#[test]
fn what_postgres_said_is_remembered_for_that_server_and_that_kind_of_database() {
    let Some(pg) = Pg::start("cache") else { return };
    let dir = portable_app("cache-pg", "postgres");
    let cache = private_cache("cache-pg-cache");
    let env = [("KUMI_CACHE", cache.to_str().unwrap())];
    let (ok, out) = pg.kumi_with(&dir, &["test"], &env);
    assert!(ok && out.contains("(1 shards run, 0 unchanged)"), "{out}");
    let (ok, out) = pg.kumi_with(&dir, &["test"], &env);
    assert!(ok && out.contains("(0 shards run, 1 unchanged)"), "{out}");

    // The pass is recorded with the server it was earned on. One that names no server (as a
    // record made for another server or another version would be named differently) is not believed.
    let passes: Vec<PathBuf> = std::fs::read_dir(cache.join("art"))
        .unwrap()
        .flatten()
        .flat_map(|e| std::fs::read_dir(e.path()).into_iter().flatten().flatten().map(|f| f.path()).collect::<Vec<_>>())
        .filter(|p| p.file_name().is_some_and(|n| n.to_string_lossy().starts_with("pass")))
        .collect();
    assert_eq!(passes.len(), 1, "{passes:?}");
    let name = passes[0].file_name().unwrap().to_string_lossy().into_owned();
    assert!(name.starts_with("pass-") && name.len() > 10, "a Postgres app's pass must name its server: {name}");
    std::fs::rename(&passes[0], passes[0].with_file_name("pass")).unwrap();
    let (ok, out) = pg.kumi_with(&dir, &["test"], &env);
    assert!(ok && out.contains("(1 shards run, 0 unchanged)"), "a pass that names no server was believed:\n{out}");
    std::fs::rename(&passes[0], passes[0].with_file_name("pass-0000000000000000")).unwrap();
    let (ok, out) = pg.kumi_with(&dir, &["test"], &env);
    assert!(ok && out.contains("(1 shards run, 0 unchanged)"), "a pass earned on another server was believed:\n{out}");

    // The version of the running server is on file next to it, so that naming it costs no connection.
    let said = std::fs::read_to_string(pg.dir.join("server-version")).expect("the running server's version is on file");
    assert!(said.lines().nth(1).is_some_and(|v| v.chars().next().is_some_and(|c| c.is_ascii_digit())), "{said}");
    let rechecked = std::fs::read_to_string(dir.join(".kumi/pg-check")).unwrap();

    // What a file remembers under another head (another build of the CLI, another server) is not read.
    let poisoned = rechecked.replacen("\"head\":\"", "\"head\":\"0", 1).replace("SELECT COUNT(*) FROM things", "SELECT nonsense FROM nowhere");
    assert_ne!(poisoned, rechecked);
    std::fs::write(dir.join(".kumi/pg-check"), &poisoned).unwrap();
    let (ok, out) = pg.kumi_with(&dir, &["check"], &env);
    assert!(ok, "{out}");
    let after = std::fs::read_to_string(dir.join(".kumi/pg-check")).unwrap();
    assert!(after.contains("SELECT COUNT(*) FROM things") && !after.contains("nonsense"), "{after}");

    // The migration check passed, for PostgreSQL. The same files as an SQLite app are another
    // question: there `INT` and `INTEGER` differ, and the remembered pass must not answer it.
    assert!(dir.join(".kumi/migrations.ok").exists());
    write(&dir, "kumi.toml", "name = \"portable\"\ndatabase = \"sqlite\"\n");
    let (ok, out) = pg.kumi_with(&dir, &["check"], &env);
    assert!(!ok && out.contains("E204") && out.contains("things"), "the PostgreSQL pass was taken for SQLite's:\n{out}");
    // And back: PostgreSQL's answer was not overwritten by SQLite's failure.
    write(&dir, "kumi.toml", "name = \"portable\"\ndatabase = \"postgres\"\n");
    let (ok, out) = pg.kumi_with(&dir, &["check"], &env);
    assert!(ok, "{out}");
    for d in [dir, cache] {
        let _ = std::fs::remove_dir_all(d);
    }
}
