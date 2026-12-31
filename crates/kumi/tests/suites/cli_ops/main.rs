//! Grouped CLI workflow, build, environment, landing, release, upgrade, and infra tests.
#[path = "../../pgkit/mod.rs"]
mod pgkit;
#[path = "../../tmpkit/mod.rs"]
mod tmpkit;

mod build;
#[path = "../../cli.rs"]
mod cli;
mod doctor;
mod envs;
mod graph_impact;
mod init;
#[path = "../../install.rs"]
mod install;
#[path = "../../land.rs"]
mod land;
mod mcp;
#[path = "../../ports.rs"]
mod ports;
mod release;
mod release_strip;
mod review2_envs;
mod review2_land;
mod upgrade;
mod waits;

/// Guard for `autotests = false` in `Cargo.toml`: every `.rs` test file under `tests/`
/// (outside helper kits and fixtures) must be wired into either `Cargo.toml` or a suite entrypoint.
#[test]
fn no_orphaned_test_files_in_tests_dir() {
    use std::collections::BTreeSet;
    use std::path::Path;

    let crate_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    let tests_dir = crate_dir.join("tests");
    let cargo_toml = std::fs::read_to_string(crate_dir.join("Cargo.toml")).unwrap();
    let mut wired = BTreeSet::new();

    for line in cargo_toml.lines() {
        if let Some(rest) = line.trim().strip_prefix("path = \"tests/")
            && let Some(rel) = rest.strip_suffix('"')
        {
            wired.insert(rel.to_string());
        }
    }

    let suites_dir = tests_dir.join("suites");
    for entry in std::fs::read_dir(&suites_dir).unwrap().flatten() {
        let p = entry.path();
        if p.is_dir() {
            let suite_name = p.file_name().unwrap().to_string_lossy().into_owned();
            let main_rs = p.join("main.rs");
            if !main_rs.is_file() {
                continue;
            }
            let text = std::fs::read_to_string(&main_rs).unwrap();
            let mut pending_path: Option<String> = None;
            for line in text.lines() {
                let t = line.trim();
                if let Some(rest) = t.strip_prefix("#[path = \"")
                    && let Some(path) = rest.strip_suffix("\"]")
                {
                    pending_path = Some(path.to_string());
                } else if let Some(rest) = t.strip_prefix("mod ")
                    && let Some(m) = rest.strip_suffix(';')
                {
                    if let Some(pp) = pending_path.take() {
                        if let Some(top) = pp.strip_prefix("../../") {
                            wired.insert(top.to_string());
                        }
                    } else {
                        wired.insert(format!("suites/{suite_name}/{m}.rs"));
                    }
                }
            }
        }
    }

    let mut orphans = Vec::new();
    for entry in std::fs::read_dir(&tests_dir).unwrap().flatten() {
        let p = entry.path();
        if p.extension().is_some_and(|e| e == "rs") {
            let name = p.file_name().unwrap().to_string_lossy().into_owned();
            if !wired.contains(&name) {
                orphans.push(format!("tests/{name}"));
            }
        }
    }
    for entry in std::fs::read_dir(&suites_dir).unwrap().flatten() {
        let p = entry.path();
        if p.is_dir() {
            let suite_name = p.file_name().unwrap().to_string_lossy().into_owned();
            for sub in std::fs::read_dir(&p).unwrap().flatten() {
                let sp = sub.path();
                if sp.extension().is_some_and(|e| e == "rs") {
                    let fname = sp.file_name().unwrap().to_string_lossy().into_owned();
                    let rel = format!("suites/{suite_name}/{fname}");
                    if !wired.contains(&rel) {
                        orphans.push(format!("tests/{rel}"));
                    }
                }
            }
        }
    }
    orphans.sort();
    assert!(orphans.is_empty(), "test files under crates/kumi/tests/ not wired into Cargo.toml or tests/suites/*/main.rs (autotests = false): {orphans:?}");
}
