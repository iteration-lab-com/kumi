//! Helpers are compiled as crates of their own, only those the tests that run need, and the
//! calls between them never come back to where they began.
//!
//!   cargo test -p kumi --test helper_crates
use crate::capkit;
use crate::tmpkit;
use capkit::kumi;
use std::path::{Path, PathBuf};

fn app(name: &str, helpers: &[(&str, &str)]) -> PathBuf {
    let spec = |route: &str| {
        format!(
            "kind = \"action\"\nroute = \"POST /{route}\"\nactor = \"public\"\n\n[input]\nn = {{ type = \"int\", min = 0, max = 100 }}\n\n[output]\nsaid = \"text\"\n\n[[example]]\nname = \"doubles for {route}\"\nanonymous = true\ninput = {{ n = 4 }}\nok = {{ said = \"8\" }}\n"
        )
    };
    let body = |call: &str| format!("pub fn run(_cx: &mut Cx, input: Input) -> Result<Output, Error> {{\n    Ok(Output {{ said: {call} }})\n}}\n");
    let mut files = vec![
        ("kumi.toml".to_string(), "name = \"calc\"\n".to_string()),
        ("schema.sql".to_string(), "CREATE TABLE t (id INTEGER PRIMARY KEY);\n".to_string()),
        ("scripts/shop/plain/spec.toml".to_string(), spec("plain")),
        ("scripts/shop/plain/body.rs".to_string(), body("(input.n * 2).to_string()")),
    ];
    for name in ["total", "other"] {
        files.push((format!("scripts/shop/{name}/spec.toml"), spec(name)));
        files.push((format!("scripts/shop/{name}/body.rs"), body("helpers::show::text(input.n)")));
    }
    files.push(("scripts/desk/one/spec.toml".to_string(), spec("one")));
    files.push(("scripts/desk/one/body.rs".to_string(), body("helpers::calc::twice(input.n).to_string()")));
    files.extend(helpers.iter().map(|(n, t)| (format!("helpers/{n}.rs"), t.to_string())));
    let files: Vec<(&str, &str)> = files.iter().map(|(a, b)| (a.as_str(), b.as_str())).collect();
    tmpkit::own(capkit::app(&format!("helper-crates-{name}"), &files))
}

const CALC: (&str, &str) = ("calc", "pub fn twice(n: i64) -> i64 {\n    n.saturating_mul(2)\n}\n");
const SHOW: (&str, &str) = ("show", "pub fn text(n: i64) -> String {\n    format!(\"{}\", super::calc::twice(n))\n}\n");

/// A filter may be any part of a test's name: whatever it matches, the helpers those tests
/// use are there.
#[test]
fn part_of_a_tests_name_runs_the_tests_that_have_it() {
    let dir = app("filter", &[CALC, SHOW]);
    for (filter, passed) in [
        ("shop/total", 2),
        ("total", 2),
        ("shop/total::tests::example_1", 1),
        ("total::tests::example_1_doubles_for_total", 1),
        ("example_1", 4),
        ("doubles_for_total", 1),
        ("property", 4),
        ("shop", 6),
        ("desk", 2),
    ] {
        let (ok, out) = kumi(&dir, &["test", "--fresh", filter]);
        assert!(ok && out.contains(&format!(" {passed} tests passed")), "{filter}: {out}");
        let (ok, out) = kumi(&dir, &["test", "--quick", filter]);
        let one = if passed == 1 { "1 example or property test".to_string() } else { format!("{passed} examples and property tests") };
        assert!(ok && out.contains(&format!("kumi test --quick: {one} of ")), "{filter}: {out}");
    }
    let (ok, out) = kumi(&dir, &["test", "--fresh", "nothing_is_called_this"]);
    assert!(!ok && out.contains("A filter is a shard"), "{out}");
}

#[test]
fn helpers_that_call_each_other_in_a_circle_are_refused_however_it_is_written() {
    let check = |dir: &Path| kumi(dir, &["check"]);
    let round = "pub fn twice(n: i64) -> i64 {\n    if n <= 0 { 0 } else { super::show::again(n - 1) + 2 }\n}\n";
    let again = "pub fn again(n: i64) -> i64 {\n    super::calc::twice(n)\n}\npub fn text(n: i64) -> String {\n    super::calc::twice(n).to_string()\n}\n";
    let dir = app("circle", &[("calc", round), ("show", again)]);
    let (ok, out) = check(&dir);
    assert!(
        !ok && out
            .contains("error[E010] helpers/calc.rs: the function `calc::twice` can call itself through `show::again`: recursion is not allowed in helpers"),
        "{out}"
    );
    // Files that use each other, where no function comes back to itself, are fine as before.
    let half = "pub fn twice(n: i64) -> i64 {\n    n.saturating_mul(super::show::TWO)\n}\npub fn plain(n: i64) -> String {\n    super::show::bare(n)\n}\n";
    let text = "pub const TWO: i64 = 2;\npub fn bare(n: i64) -> String {\n    n.to_string()\n}\npub fn text(n: i64) -> String {\n    super::calc::plain(super::calc::twice(n))\n}\n";
    let dir = app("mutual", &[("calc", half), ("show", text)]);
    let (ok, out) = kumi(&dir, &["test"]);
    assert!(ok && out.contains("8 tests passed"), "{out}");
}
