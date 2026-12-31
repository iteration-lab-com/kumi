//! `kumi check` reports what the compiler finds only after its type check: arithmetic that
//! always overflows and an index that is always out of range. Both are errors by default,
//! and both used to pass `check` (and so the compiler's half of `kumi test --quick`) and
//! fail `kumi test` and `kumi build`.
//!
//!   cargo test -p kumi --test check_late -- --nocapture
use crate::pgkit;
use pgkit::*;

const COUNT: &str = r#"kind = "action"
route = "POST /count"
actor = "user"

[input]

[output]
notes = "int"

[effects]
read = ["notes"]

[query.notes]
sql = "SELECT COUNT(*) FROM notes"
returns = "scalar:int"
allow_scan = true

[[example]]
name = "counts"
input = {}
ok = { notes = 0 }
"#;

fn app(name: &str, body: &str) -> std::path::PathBuf {
    let dir = tmp(name);
    write(&dir, "kumi.toml", "name = \"late\"\n");
    write(&dir, "schema.sql", "CREATE TABLE notes (id INTEGER PRIMARY KEY, body TEXT NOT NULL);\n");
    script(
        &dir,
        "notes/count",
        COUNT,
        &format!("pub fn run(cx: &mut Cx, _input: Input) -> Result<Output, Error> {{\n{body}    Ok(Output {{ notes: cx.db.notes()? }})\n}}\n"),
    );
    dir
}

#[test]
fn check_reports_what_the_compiler_finds_after_its_type_check() {
    // A body the compiler has nothing to say about, at any stage.
    let fine = app("late-fine", "    let n: usize = 3;\n    let _ = n + 5;\n");
    let (ok, out) = kumi(&fine, &["check"]);
    assert!(ok, "{out}");

    // `n` is a usize: 3 - 5 always overflows. The type check accepts it.
    let overflow = app("late-overflow", "    let n = 3;\n    let v = vec![1i64; 2];\n    let _ = v.len() > n;\n    let m = n - 5;\n    let _ = m;\n");
    // An array of three, asked for its sixth element.
    let index = app("late-index", "    let a = [1i64, 2, 3];\n    let _ = a[5];\n");
    for (dir, lint, says) in
        [(&overflow, "arithmetic_overflow", "attempt to compute `3_usize - 5_usize`"), (&index, "unconditional_panic", "index out of bounds")]
    {
        for command in [&["check"][..], &["test", "--quick"], &["test"], &["build"]] {
            let (ok, out) = kumi(dir, command);
            assert!(!ok && out.contains(lint) && out.contains(says), "`kumi {}` must report {lint}:\n{out}", command.join(" "));
            // Against the body, where its author wrote it.
            assert!(out.contains("scripts/notes/count/body.rs"), "`kumi {}`:\n{out}", command.join(" "));
        }
    }
    // Nothing of the check's object code is kept: not in the app folder, not in the cache.
    let (ok, out) = kumi(&fine, &["check"]);
    assert!(ok, "{out}");
    let mut objects = Vec::new();
    let mut walk = vec![fine.join(".kumi")];
    while let Some(d) = walk.pop() {
        for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
            let p = e.path();
            if p.is_dir() && !p.ends_with("incr") {
                walk.push(p);
            } else if p.extension().is_some_and(|x| x == "o") {
                objects.push(p);
            }
        }
    }
    assert!(objects.is_empty(), "a check left object code behind: {objects:?}");
    for d in [fine, overflow, index] {
        let _ = std::fs::remove_dir_all(d);
    }
}
