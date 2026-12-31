//! `kumi serve` says what it builds before a build that is not in the cache, and says
//! nothing when everything is. The app prints its first line only when it listens, so without
//! this a first start (seconds, or a minute with SQLite to build) could not be told from a
//! start that hung. The line goes to standard error; standard output is as it always was.
use crate::pgkit;
use pgkit::*;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// A body no cache has seen: the mark in its first line is this run's own.
fn body(n: i64) -> String {
    let mark = format!("{}_{}", std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos());
    format!("// {mark}\npub fn run(_cx: &mut Cx, _input: Input) -> Result<Output, Error> {{\n    Ok(Output {{ n: {n} }})\n}}\n")
}

fn app(name: &str) -> PathBuf {
    let dir = tmp(name);
    write(&dir, "kumi.toml", "name = \"says\"\n");
    write(&dir, "schema.sql", "CREATE TABLE notes (id INTEGER PRIMARY KEY, body TEXT NOT NULL);\n");
    script(
        &dir,
        "notes/answer",
        "kind = \"action\"\nroute = \"POST /answer\"\nactor = \"public\"\n\n[input]\n\n[output]\nn = \"int\"\n\n[effects]\n\n[[example]]\nname = \"answers\"\ninput = {}\nok = { n = 1 }\n",
        &body(1),
    );
    dir
}

/// Start `kumi serve`, wait until the app listens, stop it. Standard output and standard
/// error, each as it was written.
fn serve(dir: &Path, more: &[&str], tag: &str) -> (String, String) {
    let (out, err) = (tmp(&format!("{tag}.out")), tmp(&format!("{tag}.err")));
    let mut child = Command::new(kumi_bin())
        .arg("serve")
        .args(more)
        .arg("--dir")
        .arg(dir)
        .env("KUMI_ADDR", "127.0.0.1:0")
        .stdin(Stdio::null())
        .stdout(std::fs::File::create(&out).unwrap())
        .stderr(std::fs::File::create(&err).unwrap())
        .spawn()
        .expect("start kumi serve");
    let read = |p: &Path| std::fs::read_to_string(p).unwrap_or_default();
    let until = Instant::now() + Duration::from_secs(180);
    while !read(&out).contains("listening on http://") {
        let gone = child.try_wait().unwrap().is_some();
        if gone || Instant::now() >= until {
            let _ = child.kill();
            let _ = child.wait();
            panic!("kumi serve {}:\n{}{}", if gone { "stopped" } else { "did not listen" }, read(&out), read(&err));
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    let _ = child.kill();
    let _ = child.wait();
    (read(&out), read(&err))
}

fn building(err: &str) -> Vec<&str> {
    err.lines().filter(|l| l.starts_with("kumi serve: building")).collect()
}

#[test]
fn a_build_that_is_not_cached_is_announced_and_a_cached_one_is_not() {
    let dir = app("says-building");
    // Nothing of this app is in the cache: one line, on standard error, before the build.
    let (out, err) = serve(&dir, &[], "says-cold");
    let lines = building(&err);
    assert_eq!(lines.len(), 1, "standard error:\n{err}");
    // The shard is named by number; the runtime and SQLite come first in the line when this
    // is the first build on the machine, which the tests' shared cache usually is not.
    assert!(lines[0].ends_with("1 of 1 shard before it can start..."), "{}", lines[0]);
    if !lines[0].contains("the runtime") {
        assert_eq!(lines[0], "kumi serve: building 1 of 1 shard before it can start...");
    }
    // Standard output is what it always was: the app's own first line and nothing before it.
    assert!(out.starts_with("says listening on http://127.0.0.1:"), "{out:?}");
    assert!(!out.contains("building"), "{out:?}");

    // The same app again: everything is cached, and nothing is said.
    let (out, err) = serve(&dir, &[], "says-warm");
    assert_eq!(building(&err), Vec::<&str>::new(), "standard error:\n{err}");
    assert!(out.starts_with("says listening on http://127.0.0.1:"), "{out:?}");

    // A changed script is a build again: the line is back.
    write(&dir, "scripts/notes/answer/body.rs", &body(1));
    let (_, err) = serve(&dir, &[], "says-changed");
    assert_eq!(building(&err).len(), 1, "standard error:\n{err}");

    // With --json nothing but what --json prints is written, on either stream.
    write(&dir, "scripts/notes/answer/body.rs", &body(1));
    let (_, err) = serve(&dir, &["--json"], "says-json");
    assert_eq!(building(&err), Vec::<&str>::new(), "standard error:\n{err}");
}
