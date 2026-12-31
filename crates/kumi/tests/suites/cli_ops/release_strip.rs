//! A release build: nothing is printed that is not the build's own report, and the binary
//! holds no symbols it does not need, whatever tools the machine's toolchain came with.
use crate::pgkit;
use pgkit::*;

#[test]
fn a_release_build_says_nothing_of_its_tools_and_leaves_no_local_symbols() {
    let dir = tmp("relbin");
    write(&dir, "kumi.toml", "name = \"plain\"\n");
    write(&dir, "schema.sql", "CREATE TABLE notes (id INTEGER PRIMARY KEY, body TEXT NOT NULL);\n");
    script(
        &dir,
        "notes/count",
        "kind = \"page\"\nroute = \"GET /notes\"\nactor = \"public\"\n\n[input]\n\n[output]\nn = \"int\"\n\n[effects]\nread = [\"notes\"]\n\n[query.n]\nsql = \"SELECT COUNT(*) FROM notes\"\nreturns = \"scalar:int\"\nallow_scan = true\n\n[[example]]\nname = \"counts\"\ninput = {}\nok = { n = 0 }\n",
        "pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {\n    let _ = input;\n    Ok(Output { n: cx.db.n()? })\n}\n",
    );
    write(&dir, "scripts/notes/count/view.html", "<p>{{ n }}</p>\n");
    let result = std::process::Command::new(kumi_bin()).args(["build", "--release", "--dir"]).arg(&dir).output().expect("run kumi");
    let stdout = String::from_utf8_lossy(&result.stdout);
    let out = format!("{stdout}{}", String::from_utf8_lossy(&result.stderr));
    assert!(result.status.success(), "{out}");
    // The compiler had nothing to say: no warning about a tool it could not run.
    assert!(!out.contains("warning") && !out.contains("objcopy"), "{out}");
    // The last line is the binary and the one before it the manifest, as `kumi release` reads them.
    let lines: Vec<&str> = stdout.lines().collect();
    let binary = std::path::PathBuf::from(lines[lines.len() - 1]);
    assert!(binary.ends_with(".kumi/release/plain") && binary.is_file() && lines[lines.len() - 2].ends_with("plain.manifest.toml"), "{out}");
    // No function that is private to the program is named in it. (`nm` marks those with a
    // small `t`; a stripped Linux binary has no symbol table for it to read at all.)
    match std::process::Command::new("nm").arg(&binary).output() {
        Ok(nm) => {
            let local = String::from_utf8_lossy(&nm.stdout).lines().filter(|l| l.contains(" t ")).count();
            assert_eq!(local, 0, "the release binary still names {local} local functions");
        }
        Err(_) => println!("skipped: nm not found, so the binary's symbols were NOT looked at"),
    }
    // The same sources give the same binary again: the manifest's hash does not depend on the run.
    let first = std::fs::read(&binary).unwrap();
    let (ok, out) = kumi(&dir, &["build", "--release", "--fresh"]);
    assert!(ok, "{out}");
    assert!(std::fs::read(&binary).unwrap() == first, "two release builds of the same sources differ");
    let _ = std::fs::remove_dir_all(&dir);
}
