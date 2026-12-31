//! What the interpreter remembers of a script is forgotten when anything it read changes,
//! also what stands in `kumi.toml` and not in the script.
//!
//!   cargo test -p kumi --test quick_remembered
use crate::capkit;
use crate::tmpkit;
use capkit::kumi;

#[test]
fn a_change_of_kumi_toml_is_a_change_of_what_a_page_shows() {
    let toml =
        |decimal: &str, thousands: &str, more: &str| format!("name = \"shop\"\n\n[locale]\ndecimal = \"{decimal}\"\nthousands = \"{thousands}\"\n{more}");
    let spec = r#"kind = "page"
route = "GET /total"
actor = "public"

[output]
total = "int"

[[example]]
name = "as it is written here"
anonymous = true
ok = { total = 123450 }
html_contains = ["1.234,50"]
"#;
    let body = "pub fn run(_cx: &mut Cx, _input: Input) -> Result<Output, Error> {\n    Ok(Output { total: 123450 })\n}\n";
    let dir = tmpkit::own(capkit::app(
        "remembered-locale",
        &[
            ("kumi.toml", &toml(".", ",", "")),
            ("schema.sql", "CREATE TABLE t (id INTEGER PRIMARY KEY);\n"),
            ("scripts/shop/total/spec.toml", spec),
            ("scripts/shop/total/body.rs", body),
            ("scripts/shop/total/view.html", "<p>{{ total | money }}</p>\n"),
        ],
    ));
    let quick = |ok: bool, remembered: bool| {
        let (was_ok, out) = kumi(&dir, &["test", "--quick"]);
        assert!(was_ok == ok && out.contains("as found before") == remembered, "{out}");
    };
    quick(false, false);
    quick(false, true);
    std::fs::write(dir.join("kumi.toml"), toml(",", ".", "")).unwrap();
    quick(true, false);
    quick(true, true);
    // What no script reads changes nothing.
    std::fs::write(dir.join("kumi.toml"), toml(",", ".", "# a comment\n")).unwrap();
    quick(true, true);
    std::fs::write(dir.join("kumi.toml"), toml(".", ",", "")).unwrap();
    quick(false, false);
}
