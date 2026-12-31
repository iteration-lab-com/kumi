//! The gate counts every warning clippy gives, also one that has no place in a file.
//!
//! `tools/gate.sh` counted lines of the form `file:line:col: warning`. A warning about a
//! file as a whole (the same file loaded as two modules) is printed without a place, so two
//! such warnings passed a budget of none. The count is now every distinct warning, and any
//! warning fails the step.
//!
//!   cargo test -p kumi --test gate_clippy
mod tmpkit;
use std::path::Path;
use std::process::Command;

/// What clippy printed (`--message-format=short`) for a workspace with three warnings: one
/// with a place, printed for two targets, and two without one.
const LOG: &str = "    Checking kumi-rt v0.0.1 (/repo/crates/kumi-rt)
crates/kumi-rt/src/gzip.rs:112:9: warning: this `if` has identical blocks
warning: `kumi-rt` (lib) generated 1 warning
crates/kumi-rt/src/gzip.rs:112:9: warning: this `if` has identical blocks
warning: `kumi-rt` (lib test) generated 1 warning (1 duplicate)
warning: file is loaded as a module multiple times: `crates/kumi/tests/pgkit/../tmpkit/mod.rs`
warning: `kumi` (test \"review2_land\") generated 1 warning
warning: file is loaded as a module multiple times: `crates/kumi/tests/background/../tmpkit/mod.rs`
warning: `kumi` (test \"smtp\") generated 1 warning
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 11.88s
";

fn count(log: &str) -> String {
    let file = tmpkit::own(std::env::temp_dir().join(format!("kumi-gate-clippy-{}.log", std::process::id())));
    std::fs::write(&file, log).unwrap();
    let gate = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tools/gate.sh");
    let out = Command::new("sh").arg(gate).arg("--clippy-count").arg(&file).output().expect("run tools/gate.sh");
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

#[test]
fn a_warning_without_a_place_is_counted() {
    assert_eq!(count(LOG), "3");
    assert_eq!(count("    Checking kumi v0.0.1\n    Finished `dev` profile [unoptimized + debuginfo] target(s) in 1.0s\n"), "0");
    // A lint's name in brackets, as some versions print it, is a warning too.
    assert_eq!(count("src/a.rs:1:1: warning[clippy::x]: one\nwarning: unused manifest key: profile\n"), "2");
}
