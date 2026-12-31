//! A command that waits for a lock says so. `check`, `test`, `build` and `serve` share a cache
//! and a place to compile in with every other kumi on the machine, and wait their turn for
//! both. A wait of more than two seconds used to pass in silence, so a command that printed
//! nothing could not be told from one that hung. Now one line on standard error names what is
//! waited for, the process that holds the lock, and the lock.
use crate::pgkit;
use pgkit::*;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

const BODY: &str = "scripts/notes/answer/body.rs";

/// A body no cache has seen: the mark in its first line is this run's own, so the shard is
/// compiled every time, in the cache every other test uses.
fn body(n: i64) -> String {
    let mark = format!("{}_{}", std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos());
    format!("// {mark}\npub fn run(_cx: &mut Cx, _input: Input) -> Result<Output, Error> {{\n    Ok(Output {{ n: {n} }})\n}}\n")
}

/// One script, tested once, so that the place it is compiled in is there.
fn app(name: &str) -> PathBuf {
    let dir = tmp(name);
    write(&dir, "kumi.toml", "name = \"waits\"\n");
    write(&dir, "schema.sql", "CREATE TABLE notes (id INTEGER PRIMARY KEY, body TEXT NOT NULL);\n");
    script(
        &dir,
        "notes/answer",
        "kind = \"action\"\nroute = \"POST /answer\"\nactor = \"public\"\n\n[input]\n\n[output]\nn = \"int\"\n\n[effects]\n\n[[example]]\nname = \"answers\"\ninput = {}\nok = { n = 1 }\n",
        &body(1),
    );
    let (ok, out, err) = run(&dir, &["test"]);
    assert!(ok, "{out}{err}");
    // The folder as the system names it: where the temp folder is reached through a link
    // (macOS), kumi names the lock by the real path, and so must the lines expected here.
    dir.canonicalize().unwrap()
}

/// Whether it succeeded, standard output, standard error.
fn run(dir: &Path, args: &[&str]) -> (bool, String, String) {
    let out = Command::new(kumi_bin()).args(args).arg("--dir").arg(dir).output().expect("run kumi");
    (out.status.success(), String::from_utf8_lossy(&out.stdout).into_owned(), String::from_utf8_lossy(&out.stderr).into_owned())
}

/// The place the shard's tests are compiled in: its name with `.lock` is the folder that is
/// one kumi's turn there, with `.busy` the file a compiler and what it starts keep locked.
fn place(dir: &Path) -> PathBuf {
    let places = dir.join(".kumi/snap/test");
    let name = std::fs::read_dir(&places)
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .find(|n| n.starts_with("shard_notes") && !n.contains('.'))
        .unwrap_or_else(|| panic!("no place for the shard in {}", places.display()));
    places.join(name)
}

/// A changed body (and the example that goes with it), so that the next `kumi test` has
/// to compile in that place.
fn next_body(dir: &Path, n: i64) {
    write(dir, BODY, &body(n));
    let spec = dir.join("scripts/notes/answer/spec.toml");
    let text = std::fs::read_to_string(&spec).unwrap();
    let at = text.find("ok = { n = ").expect("the example's answer");
    std::fs::write(&spec, format!("{}ok = {{ n = {n} }}\n", &text[..at])).unwrap();
}

/// The path as kumi prints it: with the folder it is in resolved. The temp folder is behind
/// a symlink on macOS (`/var` is `/private/var`), and kumi names the place it really works in.
fn real(path: &std::path::Path) -> std::path::PathBuf {
    match (path.parent().and_then(|p| p.canonicalize().ok()), path.file_name()) {
        (Some(folder), Some(name)) => folder.join(name),
        _ => path.to_path_buf(),
    }
}

#[test]
fn a_wait_for_another_kumis_turn_names_the_lock_and_its_holder() {
    let dir = app("waits-turn");
    let lock = place(&dir).with_extension("lock");
    // Another kumi has the place: its lock folder, with its process id in it, kept fresh
    // (as a live holder keeps it) for four seconds and then given up.
    std::fs::create_dir(&lock).unwrap();
    std::fs::write(lock.join("owner"), "424242 00000000deadbeef").unwrap();
    let held = lock.clone();
    let holder = std::thread::spawn(move || {
        let until = Instant::now() + Duration::from_secs(4);
        while Instant::now() < until {
            let _ = std::fs::File::open(&held).and_then(|f| f.set_modified(std::time::SystemTime::now()));
            std::thread::sleep(Duration::from_millis(200));
        }
        std::fs::remove_dir_all(&held).unwrap();
    });
    next_body(&dir, 2);
    let started = Instant::now();
    let (ok, out, err) = run(&dir, &["test"]);
    holder.join().unwrap();
    assert!(ok && out.contains("2 tests passed"), "{out}{err}");
    assert!(started.elapsed() >= Duration::from_secs(3), "it did not wait for the lock: {:?}", started.elapsed());
    let line = format!("kumi: waiting for `shard_notes` in this checkout: process 424242 holds the lock {}", real(&lock).display());
    assert_eq!(err.lines().filter(|l| l.starts_with("kumi: waiting for")).collect::<Vec<_>>(), [line.as_str()], "standard error:\n{err}");

    // A wait that is over within two seconds is not worth a line.
    std::fs::create_dir(&lock).unwrap();
    std::fs::write(lock.join("owner"), "424242 00000000deadbeef").unwrap();
    let held = lock.clone();
    let holder = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(600));
        std::fs::remove_dir_all(&held).unwrap();
    });
    next_body(&dir, 3);
    let (ok, out, err) = run(&dir, &["test"]);
    holder.join().unwrap();
    assert!(ok && out.contains("2 tests passed"), "{out}{err}");
    assert!(!err.contains("waiting for"), "{err}");
}

#[test]
fn a_wait_for_an_earlier_compiler_names_the_lock_and_who_took_it() {
    let dir = app("waits-compiler");
    let busy = place(&dir).with_extension("busy");
    // An earlier build's compiler is still at work in the place: the file is locked, as that
    // compiler holds it, and says who took the lock. Let go after four seconds.
    let file = std::fs::File::options().read(true).write(true).create(true).truncate(true).open(&busy).unwrap();
    file.try_lock().expect("nobody holds the place's lock between builds");
    std::fs::write(&busy, "434343").unwrap();
    let holder = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_secs(4));
        drop(file);
    });
    next_body(&dir, 2);
    let started = Instant::now();
    let (ok, out, err) = run(&dir, &["test"]);
    holder.join().unwrap();
    assert!(ok && out.contains("2 tests passed"), "{out}{err}");
    assert!(started.elapsed() >= Duration::from_secs(3), "it did not wait for the lock: {:?}", started.elapsed());
    let line = format!(
        "kumi: waiting for an earlier compilation of `shard_notes` in this checkout to end: process 434343 holds the lock {} (or a compiler or linker that process started)",
        real(&busy).display()
    );
    assert_eq!(err.lines().filter(|l| l.starts_with("kumi: waiting for")).collect::<Vec<_>>(), [line.as_str()], "standard error:\n{err}");
    // Whoever builds there next finds this run's process id in the file, not the old one.
    let said = std::fs::read_to_string(&busy).unwrap();
    assert!(said != "434343" && !said.is_empty() && said.bytes().all(|b| b.is_ascii_digit()), "{said:?}");
}
