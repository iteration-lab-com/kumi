//! `cycle` in a script body: the iterator method, which never ends, is refused with its
//! reason; a variable, a field or a helper of that name is a plain name and passes.
//!
//!   cargo test -p kumi --test body_cycle
use crate::pgkit;
use pgkit::*;
use std::sync::LazyLock;

use crate::diag;
#[allow(dead_code)]
#[path = "../../../src/spec/body.rs"]
mod body;

/// The keywords `body.rs` reads as `super::KEYWORDS`, taken from `spec.rs`.
static KEYWORDS: LazyLock<Vec<&'static str>> = LazyLock::new(|| {
    let src = include_str!("../../../src/spec.rs");
    let list = src.split("const KEYWORDS: &[&str] = &[").nth(1).and_then(|rest| rest.split("];").next()).expect("spec.rs has the keyword list");
    list.split(',').map(|w| w.trim().trim_matches('"')).filter(|w| !w.is_empty()).collect()
});

/// What the rules say about a body: one line per problem, `message / fix`.
fn problems(src: &str) -> Vec<String> {
    let mut d = diag::Diags::default();
    let generated = ["Input", "Output", "Error", "Cx"].map(String::from);
    body::check(src, "scripts/a/b/body.rs", &generated, &mut d);
    d.list.into_iter().map(|p| format!("{} / {}", p.msg, p.fix.unwrap_or_default())).collect()
}

fn run_with(stmts: &str) -> String {
    format!("pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {{\n    {stmts}\n    Ok(Output {{ id: 1 }})\n}}\n")
}

#[test]
fn a_variable_field_or_helper_named_cycle_passes() {
    for (name, src) in [
        ("variable", run_with("let cycle = 3;\n    let _next = cycle + 1;")),
        ("mutable variable", run_with("let mut cycle = 0;\n    for _ in 0..3 { cycle += 1; }\n    let _c = cycle;")),
        ("field", format!("struct Billing {{ cycle: i64 }}\n{}", run_with("let b = Billing { cycle: 30 };\n    let _days = b.cycle * 2;"))),
        ("helper", format!("fn cycle(n: i64) -> i64 {{ n % 7 }}\n{}", run_with("let _day = cycle(9);"))),
        ("in a string and a comment", run_with("let _s = \".cycle()\"; // .cycle() here is text")),
    ] {
        let found = problems(&src);
        assert!(found.is_empty(), "{name}: expected no problem, got {found:?}\n{src}");
    }
}

#[test]
fn the_cycle_method_is_refused_with_its_reason() {
    for (name, stmts) in [
        ("call", "let _n = [1, 2].iter().cycle().take(5).count();"),
        ("call with spaces", "let _n = [1, 2].iter() . cycle ( ).take(5).count();"),
        ("call across lines", "let _n = [1, 2]\n        .iter()\n        .cycle\n        ()\n        .take(5)\n        .count();"),
        ("path call", "let _n = Iterator::cycle([1, 2].iter()).take(5).count();"),
        ("path as a value", "let _n: Vec<i64> = vec![[1].iter()].into_iter().map(Iterator::cycle).map(|c| c.take(1).count() as i64).collect();"),
    ] {
        let found = problems(&run_with(stmts));
        assert!(
            found.iter().any(|p| p.contains("`cycle` is not allowed") && p.contains("never ends")),
            "{name}: expected `cycle` refused with its reason, got {found:?}"
        );
    }
}

/// End to end: a body that names a variable `cycle` passes `kumi check`, the rules and the
/// compiler both; one that calls `.cycle()` is refused with E010 against body.rs.
#[test]
fn kumi_check_passes_the_variable_and_refuses_the_call() {
    let spec = "kind = \"action\"\nroute = \"POST /plan\"\nactor = \"user\"\n\n[input]\nn = { type = \"int\", min = 1, max = 12 }\n\n[output]\nid = \"int\"\n\n[[example]]\nname = \"a monthly plan\"\ninput = { n = 3 }\nok = { id = 4 }\n";
    let make = |name: &str, body: &str| {
        let dir = tmp(name);
        write(&dir, "kumi.toml", "name = \"plans\"\n");
        write(&dir, "schema.sql", "CREATE TABLE plans (id INTEGER PRIMARY KEY, months INTEGER NOT NULL);\n");
        script(&dir, "billing/plan", spec, body);
        dir
    };
    let ok_dir = make(
        "cycle-variable",
        "pub fn run(_cx: &mut Cx, input: Input) -> Result<Output, Error> {\n    let cycle = input.n;\n    Ok(Output { id: cycle + 1 })\n}\n",
    );
    let (ok, out) = kumi(&ok_dir, &["check"]);
    assert!(ok, "a variable named `cycle` should pass:\n{out}");
    let bad_dir = make(
        "cycle-call",
        "pub fn run(_cx: &mut Cx, input: Input) -> Result<Output, Error> {\n    let n = [1i64].iter().cycle().take(input.n as usize).count() as i64;\n    Ok(Output { id: n + 1 })\n}\n",
    );
    let (ok, out) = kumi(&bad_dir, &["check"]);
    assert!(!ok && out.contains("error[E010]") && out.contains("body.rs") && out.contains("`cycle` is not allowed"), "`.cycle()` should be refused:\n{out}");
}
