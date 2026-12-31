//! `kumi test a b c`: several filters in one call run every test any of them picks, the
//! compiled tests and `--quick` alike; a filter that picks nothing still fails the run.
//!
//!   cargo test -p kumi --test test_filters
use crate::pgkit;
use pgkit::*;
use std::path::PathBuf;

fn spec(route: &str, example: &str) -> String {
    format!(
        "kind = \"action\"\nroute = \"POST /{route}\"\nactor = \"user\"\n\n[input]\nn = {{ type = \"int\", min = 1, max = 1000 }}\n\n[output]\ntwice = \"int\"\n\n[[example]]\nname = \"{example}\"\ninput = {{ n = 2 }}\nok = {{ twice = 4 }}\n"
    )
}

const BODY: &str = "pub fn run(_cx: &mut Cx, input: Input) -> Result<Output, Error> {\n    Ok(Output { twice: input.n * 2 })\n}\n";

/// Four scripts in three shards: `alpha/one`, `beta/two`, `beta/three`, `gamma/four`.
fn app(name: &str) -> PathBuf {
    let dir = tmp(name);
    write(&dir, "kumi.toml", "name = \"filters\"\n");
    write(&dir, "schema.sql", "CREATE TABLE marks (id INTEGER PRIMARY KEY, n INTEGER NOT NULL);\n");
    for (id, route, example) in [
        ("alpha/one", "one", "doubles in one"),
        ("beta/two", "two", "doubles in two"),
        ("beta/three", "three", "doubles in three"),
        ("gamma/four", "four", "doubles in four"),
    ] {
        script(&dir, id, &spec(route, example), BODY);
    }
    dir
}

/// The number in `N tests passed` of a passing run.
fn passed(dir: &std::path::Path, args: &[&str]) -> usize {
    let (ok, out) = kumi(dir, args);
    assert!(ok, "kumi {args:?} failed:\n{out}");
    let line = out.lines().find(|l| l.starts_with("kumi test: ")).unwrap_or_else(|| panic!("no verdict line in kumi {args:?}:\n{out}"));
    let at = line.find(" tests passed").unwrap_or_else(|| panic!("no test count in kumi {args:?}:\n{out}"));
    line[..at].rsplit(|c: char| !c.is_ascii_digit()).next().unwrap().parse().unwrap()
}

#[test]
fn several_filters_run_the_union_of_what_each_picks() {
    let dir = app("union");
    let alpha = passed(&dir, &["test", "alpha"]);
    let two = passed(&dir, &["test", "beta/two"]);
    let gamma = passed(&dir, &["test", "gamma"]);
    let all = passed(&dir, &["test"]);
    assert!(alpha > 0 && two > 0 && gamma > 0 && all > alpha + two + gamma, "alpha {alpha}, beta/two {two}, gamma {gamma}, all {all}");
    // Two whole shards, then a shard and a script in another, then a script beside its own shard.
    assert_eq!(passed(&dir, &["test", "alpha", "gamma"]), alpha + gamma);
    assert_eq!(passed(&dir, &["test", "alpha", "beta/two"]), alpha + two);
    assert_eq!(passed(&dir, &["test", "--fresh", "gamma", "beta/two", "alpha"]), alpha + two + gamma);
    assert_eq!(passed(&dir, &["test", "gamma", "gamma/four"]), gamma, "a script inside a shard named beside it runs once");
    // Part of a test name, beside a shard.
    assert_eq!(passed(&dir, &["test", "alpha", "doubles_in_three"]), alpha + passed(&dir, &["test", "doubles_in_three"]));
}

#[test]
fn a_filter_that_picks_nothing_fails_the_run_and_is_named() {
    let dir = app("union-none");
    let (ok, out) = kumi(&dir, &["test", "alpha", "nothing_is_called_this"]);
    assert!(!ok && out.contains("no test matches `nothing_is_called_this`"), "{out}");
}

#[test]
fn quick_runs_each_filter() {
    let dir = app("union-quick");
    let (ok, out) = kumi(&dir, &["test", "--quick", "alpha", "beta/two"]);
    assert!(ok, "{out}");
    // Single-pass union: one compiler check and one summary covering both scripts.
    assert_eq!(out.matches("the code is valid per the compiler").count(), 1, "expected 1 compiler check:\n{out}");
    assert_eq!(out.matches("kumi test --quick: ok").count(), 1, "expected 1 summary line:\n{out}");
    assert!(out.contains("behaviour of 2 scripts by kumi's interpreter"), "expected 2 scripts in union:\n{out}");
    let (ok, out) = kumi(&dir, &["test", "--quick", "alpha", "nothing_is_called_this"]);
    assert!(!ok && out.contains("no test matches `nothing_is_called_this`"), "a quick filter that picks nothing should fail and name it:\n{out}");
}
