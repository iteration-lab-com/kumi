//! `kumi init` ends by saying what to do next. This test does exactly what it says, command
//! for command, and expects what it promises: a first passing `kumi test`.
use crate::tmpkit;
use std::process::Command;

fn run(dir: &std::path::Path, args: &[&str]) -> (bool, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_kumi")).args(args).current_dir(dir).output().expect("run kumi");
    (out.status.success(), format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr)))
}

#[test]
fn the_next_steps_init_prints_lead_to_a_passing_test() {
    let parent = tmpkit::own(std::env::temp_dir().join(format!("kumi-init-{}", std::process::id())));
    let _ = std::fs::remove_dir_all(&parent);
    std::fs::create_dir_all(&parent).unwrap();
    let (ok, said) = run(&parent, &["init", "shop"]);
    assert!(ok, "{said}");
    assert!(said.contains("created shop/ (kumi.toml, schema.sql, AGENTS.md, .gitignore)"), "{said}");

    // The guide agent tools read on every request is in the app, whole; one a person wrote is kept.
    let short = run(&parent, &["docs", "short"]).1;
    let guide = std::fs::read_to_string(parent.join("shop/AGENTS.md")).unwrap();
    assert!(guide.starts_with("# Working in this app\n") && guide.ends_with(&short), "{guide}");
    std::fs::create_dir_all(parent.join("kept")).unwrap();
    std::fs::write(parent.join("kept/AGENTS.md"), "ours\n").unwrap();
    let (ok, out) = run(&parent, &["init", "kept"]);
    assert!(ok && out.contains("kumi docs short >> AGENTS.md"), "{out}");
    assert_eq!(std::fs::read_to_string(parent.join("kept/AGENTS.md")).unwrap(), "ours\n");

    // The commands under "to a first passing test", as printed: `cd <folder>`, then `kumi ...` lines.
    let steps: Vec<&str> = said
        .lines()
        .skip_while(|l| !l.contains("to a first passing test"))
        .skip(1)
        .take_while(|l| !l.trim().is_empty())
        .map(|l| l.split('#').next().unwrap().trim())
        .filter(|l| !l.is_empty())
        .collect();
    assert_eq!(steps, ["cd shop", "kumi new notes/add", "kumi test"], "{said}");
    let app = parent.join("shop");
    let mut last = String::new();
    for step in &steps[1..] {
        let args: Vec<&str> = step.split_whitespace().skip(1).collect();
        let (ok, out) = run(&app, &args);
        assert!(ok, "`{step}` failed:\n{out}");
        last = out;
    }
    assert!(last.contains("kumi test: ok") && last.contains("2 tests passed"), "{last}");

    // The later steps name commands that exist, and the file init wrote names settings that do.
    assert!(said.contains("kumi show notes/add") && said.contains("kumi docs") && said.contains("kumi serve"), "{said}");
    assert!(run(&app, &["show", "notes/add"]).0);
    let toml = std::fs::read_to_string(app.join("kumi.toml")).unwrap();
    assert!(toml.contains("# database = \"postgres\"") && toml.contains("# [fixtures]") && toml.contains("# [[invariant]]"), "{toml}");
    // With the commented settings switched on (database aside) the file still reads.
    let on = toml.replace("# [fixtures]", "[fixtures]").replace("# ada = ", "ada = ").replace("# login = ", "login = ");
    std::fs::write(app.join("kumi.toml"), on).unwrap();
    let (ok, out) = run(&app, &["check"]);
    assert!(ok, "{out}");
    let _ = std::fs::remove_dir_all(&parent);
}
