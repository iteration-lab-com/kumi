//! Namespace imports in a helper must keep the siblings reachable before
//! the helpers were partitioned into separate libraries.
use crate::pgkit;
use pgkit::*;

#[test]
fn helper_namespace_imports_resolve_siblings_in_filtered_tests() {
    let dir = tmp("helper-imports");
    write(&dir, "kumi.toml", "name = \"globs\"\n");
    write(&dir, "schema.sql", "CREATE TABLE items (id INTEGER PRIMARY KEY);\n");
    write(&dir, "helpers/math.rs", "pub fn inc(n: i64) -> i64 { n.saturating_add(1) }\n");
    write(&dir, "helpers/plain.rs", "use helpers::*; pub fn run_calc(n: i64) -> i64 { math::inc(n) }\n");
    write(&dir, "helpers/grouped.rs", "use helpers::{*}; pub fn run_calc(n: i64) -> i64 { plain::run_calc(n) }\n");
    write(&dir, "helpers/nested.rs", "use helpers::{{grouped}}; pub fn run_calc(n: i64) -> i64 { grouped::run_calc(n) }\n");
    write(&dir, "helpers/aliased.rs", "use helpers::{self as h}; pub fn run_calc(n: i64) -> i64 { h::nested::run_calc(n) }\n");
    script(
        &dir,
        "core/sum",
        r#"kind = "action"
actor = "public"
route = "POST /sum"
[input]
n = "int"
[output]
v = "int"
[[example]]
name = "add"
input = { n = 2 }
ok = { v = 3 }
"#,
        "pub fn run(_cx: &mut Cx, input: Input) -> Result<Output, Error> { Ok(Output { v: helpers::aliased::run_calc(input.n) }) }\n",
    );
    let (ok, out) = kumi(&dir, &["test", "core"]);
    assert!(ok, "{out}");
    let _ = std::fs::remove_dir_all(&dir);
}
