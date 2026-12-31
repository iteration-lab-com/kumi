//! What the fast edit loop must not cost. The compiler writes to one fixed place per checkout
//! (so that it can reuse its last run's work), and the compiler's identity and the linker are
//! remembered between runs. None of that may let a result be stored under the key of other
//! inputs than it came from:
//!
//! - two builds in one checkout at the same time, of different code, each store their own;
//! - many builds of one checkout, and builds of the same code in two checkouts, at once;
//! - what an interrupted build left in the output place is not handed out, and a compiler
//!   that outlived a killed build is waited for before its place is used again;
//! - a `rustc` on the PATH that wraps a compiler is asked every run and is the one that runs;
//! - a test binary linked with another linker is another artifact.
//!
//!   cargo test -p kumi --test fastloop -- --nocapture
use crate::pgkit;
use pgkit::*;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// A cache of this test's own; the slow part (SQLite) is borrowed from the ambient one.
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

/// A folder holding a `rustc` that writes its arguments to `log`, runs `before` (shell) when
/// asked to compile the crate `crate_name`, and then runs the real compiler. Returns the PATH
/// to run `kumi` with.
fn rustc_that_first(name: &str, crate_name: &str, before: &str) -> (PathBuf, String) {
    let dir = tmp(name);
    std::fs::create_dir_all(&dir).unwrap();
    let real = String::from_utf8(Command::new("sh").args(["-c", "command -v rustc"]).output().unwrap().stdout).unwrap().trim().to_string();
    assert!(!real.is_empty(), "no rustc on PATH");
    let log = dir.join("log");
    let text = format!(
        "#!/bin/sh\necho \"$*\" >> '{}'\ncase \" $* \" in\n  *\" --crate-name {crate_name} \"*) {before} ;;\nesac\nexec \"{real}\" \"$@\"\n",
        log.display()
    );
    std::fs::write(dir.join("rustc"), text).unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(dir.join("rustc"), std::fs::Permissions::from_mode(0o755)).unwrap();
    let path = format!("{}:{}", dir.display(), std::env::var("PATH").unwrap_or_default());
    (dir, path)
}

fn kumi(dir: &Path, args: &[&str], env: &[(&str, &str)]) -> Command {
    let mut cmd = Command::new(kumi_bin());
    cmd.args(args).arg("--dir").arg(dir).stdout(Stdio::piped()).stderr(Stdio::piped());
    for (k, v) in env {
        cmd.env(k, v);
    }
    cmd
}

fn finish(child: std::process::Child) -> (bool, String) {
    let out = child.wait_with_output().expect("run kumi");
    (out.status.success(), format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr)))
}

fn run(dir: &Path, args: &[&str], env: &[(&str, &str)]) -> (bool, String) {
    finish(kumi(dir, args, env).spawn().expect("run kumi"))
}

const BODY: &str = "scripts/notes/answer/body.rs";

fn body(n: i64) -> String {
    format!("pub fn run(_cx: &mut Cx, _input: Input) -> Result<Output, Error> {{\n    Ok(Output {{ n: {n} }})\n}}\n")
}

/// One script whose example expects 2; its body answers 1 until a test says otherwise.
fn app(name: &str) -> PathBuf {
    let dir = tmp(name);
    write(&dir, "kumi.toml", "name = \"looptest\"\n");
    write(&dir, "schema.sql", "CREATE TABLE notes (id INTEGER PRIMARY KEY, body TEXT NOT NULL);\n");
    script(
        &dir,
        "notes/answer",
        "kind = \"action\"\nroute = \"POST /answer\"\nactor = \"public\"\n\n[input]\n\n[output]\nn = \"int\"\n\n[effects]\n\n[[example]]\nname = \"answers two\"\ninput = {}\nok = { n = 2 }\n",
        &body(1),
    );
    dir
}

/// Every file of every stored artifact, as `<file name>`.
fn stored_files(cache: &Path) -> Vec<String> {
    let mut names = Vec::new();
    for art in std::fs::read_dir(cache.join("art")).unwrap().flatten() {
        for f in std::fs::read_dir(art.path()).into_iter().flatten().flatten() {
            names.push(f.file_name().to_string_lossy().into_owned());
        }
    }
    names
}

#[test]
fn two_builds_in_one_checkout_at_once_each_store_what_they_were_given() {
    let dir = app("loop-two");
    let cache = private_cache("loop-two-cache");
    let cache_s = cache.to_str().unwrap().to_string();
    // The first run hashes the wrong body and is held up inside its compiler call. While it
    // waits there, the right body is saved and a second run starts: it hashes the right body
    // and has to compile into the same place in the checkout.
    let (wrapper, slow_path) = rustc_that_first("loop-two-rustc", "shard_notes", "sleep 2");
    let first = kumi(&dir, &["test"], &[("KUMI_CACHE", &cache_s), ("PATH", &slow_path)]).spawn().unwrap();
    // The first has read the body once the compiler is asked for the shard.
    let log = wrapper.join("log");
    let started = std::time::Instant::now();
    while !std::fs::read_to_string(&log).is_ok_and(|t| t.contains("--crate-name shard_notes")) {
        assert!(started.elapsed().as_secs() < 300, "the first run never reached the compiler");
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    write(&dir, BODY, &body(2));
    let second = kumi(&dir, &["test"], &[("KUMI_CACHE", &cache_s)]).spawn().unwrap();
    let (ok_1, out_1) = finish(first);
    let (ok_2, out_2) = finish(second);
    assert!(!ok_1 && out_1.contains("the script gave 1"), "the first run must judge the body it hashed:\n{out_1}");
    assert!(ok_2 && out_2.contains("2 tests passed (1 shards run, 0 unchanged)"), "the second run must judge its own:\n{out_2}");
    // Each key holds what it names: the wrong body still fails, the right one is remembered as passing.
    write(&dir, BODY, &body(1));
    let (ok, out) = run(&dir, &["test"], &[("KUMI_CACHE", &cache_s)]);
    assert!(!ok && out.contains("the script gave 1"), "{out}");
    write(&dir, BODY, &body(2));
    let (ok, out) = run(&dir, &["test"], &[("KUMI_CACHE", &cache_s)]);
    assert!(ok && out.contains("(0 units compiled, 1 cached)") && out.contains("(0 shards run, 1 unchanged)"), "{out}");
    for d in [dir, cache, wrapper] {
        let _ = std::fs::remove_dir_all(d);
    }
}

#[test]
fn many_builds_at_once_in_one_checkout_and_of_one_key_in_two() {
    let (a, b) = (app("loop-many-a"), app("loop-many-b"));
    let cache = private_cache("loop-many-cache");
    let cache_s = cache.to_str().unwrap().to_string();
    let env = [("KUMI_CACHE", cache_s.as_str())];
    for (round, n) in [(0, 2), (1, 3), (2, 4)] {
        // The same edit in both checkouts: one key, two places to build it in.
        for d in [&a, &b] {
            write(d, BODY, &body(n));
        }
        let mut running = Vec::new();
        for d in [&a, &b] {
            for args in [&["test"][..], &["check"], &["test", "--fresh"], &["build"], &["test"]] {
                running.push((args, kumi(d, args, &env).spawn().unwrap()));
            }
        }
        for (args, child) in running {
            let (ok, out) = finish(child);
            // The example expects 2: the tests pass in round 0 and fail, by name, in the others.
            if args[0] == "test" && n != 2 {
                assert!(!ok && out.contains(&format!("the script gave {n}")), "round {round} {args:?}:\n{out}");
            } else {
                assert!(ok, "round {round} {args:?}:\n{out}");
            }
        }
    }
    // A third checkout of the first round's code compiles nothing.
    let c = app("loop-many-c");
    write(&c, BODY, &body(2));
    let (ok, out) = run(&c, &["test"], &env);
    assert!(ok && out.contains("(0 units compiled, 1 cached)") && out.contains("(0 shards run, 1 unchanged)"), "{out}");
    // Nothing is left half stored, and an artifact holds only what belongs to it.
    let left: Vec<String> = std::fs::read_dir(cache.join("art")).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
    assert!(left.iter().all(|n| !n.contains('.')), "{left:?}");
    let mut files = stored_files(&cache);
    files.sort();
    files.dedup();
    files.retain(|f| !["ok", "pass", "tests", "app"].contains(&f.as_str()) && !(f.starts_with("lib") && (f.ends_with(".rmeta") || f.ends_with(".rlib"))));
    assert!(files.is_empty(), "unexpected files in stored artifacts: {files:?}");
    for d in [a, b, c, cache] {
        let _ = std::fs::remove_dir_all(d);
    }
}

#[test]
fn what_an_interrupted_build_left_in_the_output_place_is_not_handed_out() {
    let dir = app("loop-left");
    let cache = private_cache("loop-left-cache");
    let cache_s = cache.to_str().unwrap().to_string();
    let env = [("KUMI_CACHE", cache_s.as_str())];
    let (ok, out) = run(&dir, &["test"], &env);
    assert!(!ok && out.contains("the script gave 1"), "{out}");
    // A build was killed here and left a test binary that passes everything, and more.
    let place = dir.join(".kumi/out/test/shard_notes");
    assert!(place.is_dir(), "the compiler's output place moved: this test must move with it");
    write(&place, "tests", "#!/bin/sh\necho 'test result: ok. 2 passed'\n");
    write(&place, "left-behind", "x");
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(place.join("tests"), std::fs::Permissions::from_mode(0o755)).unwrap();
    // The same failing body with one more space: a new key, compiled in that place.
    write(&dir, BODY, &body(1).replace("n: 1", "n:  1"));
    let (ok, out) = run(&dir, &["test"], &env);
    assert!(!ok && out.contains("the script gave 1"), "{out}");
    assert!(!stored_files(&cache).contains(&"left-behind".to_string()), "a file nobody compiled was stored with an artifact");
    for d in [dir, cache] {
        let _ = std::fs::remove_dir_all(d);
    }
}

/// Replace the stand-in compiler in `wrapper` by one that runs `script` (shell) when asked for
/// the crate `shard_notes`, after writing its arguments to the log, and is the real compiler
/// otherwise. In `script`, `$REAL` is the real compiler.
fn slow_compiler(wrapper: &Path, script: &str) -> String {
    let real = String::from_utf8(Command::new("sh").args(["-c", "command -v rustc"]).output().unwrap().stdout).unwrap().trim().to_string();
    let text = format!(
        "#!/bin/sh\nREAL='{real}'\ncase \" $* \" in\n  *\" --crate-name shard_notes \"*) echo \"$*\" >> '{}'\n{script} ;;\nesac\nexec \"$REAL\" \"$@\"\n",
        wrapper.join("log").display()
    );
    std::fs::write(wrapper.join("rustc"), text).unwrap();
    format!("{}:{}", wrapper.display(), std::env::var("PATH").unwrap_or_default())
}

fn wait_for(what: &str, ready: impl Fn() -> bool) {
    let started = std::time::Instant::now();
    while !ready() {
        assert!(started.elapsed().as_secs() < 300, "{what}");
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
}

/// Make the locks a killed build left behind look as old as they would be after the twenty
/// seconds nobody wants to wait in a test. Returns how many there were.
fn age_locks(dirs: &[PathBuf]) -> usize {
    let long_ago = std::time::SystemTime::now() - std::time::Duration::from_secs(600);
    let mut aged = 0;
    for locks in dirs {
        for e in std::fs::read_dir(locks).unwrap().flatten().filter(|e| e.path().extension().is_some_and(|x| x == "lock")) {
            std::fs::File::open(e.path()).unwrap().set_modified(long_ago).unwrap();
            aged += 1;
        }
    }
    aged
}

#[test]
fn the_compiler_of_a_killed_build_is_waited_for_before_its_place_is_used_again() {
    let dir = app("loop-orphan");
    let cache = private_cache("loop-orphan-cache");
    let cache_s = cache.to_str().unwrap().to_string();
    // A compiler that takes three seconds over the shard, and says when it has finished.
    let done = dir.join("compiler-done");
    let (wrapper, _) = rustc_that_first("loop-orphan-rustc", "none", "true");
    let slow_path = slow_compiler(&wrapper, &format!("sleep 3; \"$REAL\" \"$@\"; rc=$?; echo done > '{}'; exit $rc", done.display()));
    let log = wrapper.join("log");
    // The first build has the wrong body. It is killed while its compiler is at work: the
    // compiler lives on, and will write the wrong body's test binary into the checkout.
    let mut first = kumi(&dir, &["test"], &[("KUMI_CACHE", &cache_s), ("PATH", &slow_path)]).spawn().unwrap();
    wait_for("the first run never reached the compiler", || std::fs::read_to_string(&log).is_ok_and(|t| t.contains("--crate-name shard_notes")));
    first.kill().unwrap();
    first.wait().unwrap();
    assert!(!done.exists(), "the compiler finished before the build was killed: the test did not test anything");
    assert_eq!(age_locks(&[cache.join("art"), dir.join(".kumi/snap/test")]), 2, "the killed build should have left the artifact's lock and the place's lock");
    // The right body, built in the same place, while the first compiler is still on its way.
    write(&dir, BODY, &body(2));
    let (ok, out) = run(&dir, &["test"], &[("KUMI_CACHE", &cache_s)]);
    assert!(ok && out.contains("2 tests passed (1 shards run, 0 unchanged)"), "{out}");
    assert!(done.exists(), "the second build compiled in a place an earlier compiler was still writing to:\n{out}");
    // And what it stored is its own.
    let (ok, out) = run(&dir, &["test", "--fresh"], &[("KUMI_CACHE", &cache_s)]);
    assert!(ok && out.contains("2 tests passed"), "{out}");
    write(&dir, BODY, &body(1));
    let (ok, out) = run(&dir, &["test"], &[("KUMI_CACHE", &cache_s)]);
    assert!(!ok && out.contains("the script gave 1"), "{out}");
    for d in [dir, cache, wrapper] {
        let _ = std::fs::remove_dir_all(d);
    }
}

#[test]
fn a_linker_that_outlives_its_compiler_is_waited_for_too() {
    let dir = app("loop-linker-orphan");
    let cache = private_cache("loop-linker-orphan-cache");
    let cache_s = cache.to_str().unwrap().to_string();
    // A compiler that hands the work to a process of its own (as it does with the linker,
    // which gets nothing as its standard input), and then waits. That process takes three
    // seconds, writes a test binary that passes everything into the output place, and says so.
    let (done, pid) = (dir.join("linker-done"), dir.join("compiler-pid"));
    let (wrapper, _) = rustc_that_first("loop-linker-orphan-rustc", "none", "true");
    let place = dir.join(".kumi/out/test/shard_notes");
    let slow_path = slow_compiler(
        &wrapper,
        &format!(
            "( sleep 3; mkdir -p '{place}'; printf '#!/bin/sh\\necho \"test result: ok. 2 passed\"\\n' > '{place}/tests'; chmod +x '{place}/tests'; echo done > '{done}' ) < /dev/null > /dev/null 2>&1 &\necho $$ > '{pid}'; exec sleep 60",
            place = place.display(),
            done = done.display(),
            pid = pid.display()
        ),
    );
    // The build is killed, and then its compiler: only the "linker" is left, still at work.
    let mut first = kumi(&dir, &["test"], &[("KUMI_CACHE", &cache_s), ("PATH", &slow_path)]).spawn().unwrap();
    wait_for("the first run never reached the compiler", || std::fs::read_to_string(&pid).is_ok_and(|t| t.ends_with('\n')));
    first.kill().unwrap();
    first.wait().unwrap();
    let compiler = std::fs::read_to_string(&pid).unwrap().trim().to_string();
    assert!(Command::new("kill").args(["-9", &compiler]).status().unwrap().success(), "the stand-in compiler was not running");
    assert!(!done.exists(), "the linker finished before its compiler was killed: the test did not test anything");
    assert_eq!(age_locks(&[cache.join("art"), dir.join(".kumi/snap/test")]), 2);
    // The same wrong body, built again with the real compiler. It must wait for the linker
    // that is still on its way, and judge what its own compiler made: the example fails.
    let (ok, out) = run(&dir, &["test"], &[("KUMI_CACHE", &cache_s)]);
    assert!(done.exists(), "the second build used a place a linker of an earlier build was still writing to:\n{out}");
    assert!(!ok && out.contains("the script gave 1"), "{out}");
    for d in [dir, cache, wrapper] {
        let _ = std::fs::remove_dir_all(d);
    }
}

#[test]
fn a_rustc_that_wraps_a_compiler_is_asked_every_run_and_is_the_one_that_runs() {
    let dir = app("loop-wrap");
    write(&dir, BODY, &body(2));
    let cache = private_cache("loop-wrap-cache");
    let cache_s = cache.to_str().unwrap().to_string();
    let (wrapper, path) = rustc_that_first("loop-wrap-rustc", "shard_notes", "true");
    let env = [("KUMI_CACHE", cache_s.as_str()), ("PATH", path.as_str())];
    let calls = |what: &str| std::fs::read_to_string(wrapper.join("log")).unwrap_or_default().lines().filter(|l| l.contains(what)).count();
    let (ok, out) = run(&dir, &["test"], &env);
    assert!(ok, "{out}");
    assert_eq!((calls("-vV"), calls("--crate-name shard_notes")), (1, 1), "{out}");
    // The runtime was built by it too: one compiler for everything a run compiles.
    assert_eq!(calls("--crate-name kumi_rt"), 1, "{out}");
    // Nothing changed: nothing is compiled, and the wrapper is still asked what it is.
    let (ok, out) = run(&dir, &["test"], &env);
    assert!(ok && out.contains("(0 shards run, 1 unchanged)"), "{out}");
    assert_eq!((calls("-vV"), calls("--crate-name shard_notes")), (2, 1));
    // An edit: it is the wrapper that compiles, not the compiler behind it.
    write(&dir, BODY, &body(2).replace("n: 2", "n: 1 + 1"));
    let (ok, out) = run(&dir, &["test"], &env);
    assert!(ok && out.contains("(1 shards run, 0 unchanged)"), "{out}");
    assert_eq!((calls("-vV"), calls("--crate-name shard_notes")), (3, 2));
    for d in [dir, cache, wrapper] {
        let _ = std::fs::remove_dir_all(d);
    }
}

#[test]
fn a_test_binary_linked_with_another_linker_is_another_artifact() {
    let has = |program: &str| Command::new("sh").args(["-c", &format!("command -v {program}")]).output().is_ok_and(|o| o.status.success());
    if !cfg!(target_os = "linux") || !has("mold") || !has("cc") {
        println!("skipped: there is no mold on this machine to link a second binary with");
        return;
    }
    let dir = app("loop-linker");
    write(&dir, BODY, &body(2));
    let cache = private_cache("loop-linker-cache");
    let cache_s = cache.to_str().unwrap().to_string();
    // Told to leave the compiler's own linker, and told to use mold: two binaries.
    let (plain, mold) = ([("KUMI_CACHE", cache_s.as_str()), ("KUMI_LINKER", "default")], [("KUMI_CACHE", cache_s.as_str()), ("KUMI_LINKER", "mold")]);
    let (ok, out) = run(&dir, &["test"], &plain);
    assert!(ok && out.contains("(1 units compiled, 0 cached)"), "{out}");
    let (ok, out) = run(&dir, &["test"], &mold);
    assert!(ok && out.contains("(1 units compiled, 0 cached)") && out.contains("2 tests passed (1 shards run"), "{out}");
    // Each is remembered for itself. A type check links nothing and is one artifact for both.
    for env in [&plain, &mold] {
        let (ok, out) = run(&dir, &["test"], env);
        assert!(ok && out.contains("(0 units compiled, 1 cached)") && out.contains("(0 shards run, 1 unchanged)"), "{out}");
    }
    let (ok, out) = run(&dir, &["check"], &plain);
    assert!(ok && out.contains("(2 units compiled, 0 cached)"), "{out}");
    let (ok, out) = run(&dir, &["check"], &mold);
    assert!(ok && out.contains("(0 units compiled, 2 cached)"), "{out}");
    // A linker kumi does not know is refused, not ignored.
    let (ok, out) = run(&dir, &["test"], &[("KUMI_CACHE", &cache_s), ("KUMI_LINKER", "gold")]);
    assert!(!ok && out.contains("KUMI_LINKER is `gold`") && out.contains("fix:"), "{out}");
    for d in [dir, cache] {
        let _ = std::fs::remove_dir_all(d);
    }
}
