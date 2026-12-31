//! `csv-export` from version 1 to version 2. Version 1 answered JSON in pieces that a script
//! in the browser joined, because a script could not answer a file; version 2 is one page
//! that answers the file. An app that added version 1 (kept here as it was, in
//! `csv_export_v1/`) must come to version 2 by `kumi component update`: cleanly when it has
//! not touched the files, and refused, with both versions kept, when it has. The second is
//! the usual case: version 1's README told every adopter to add an example to the spec.
//!
//!   cargo test -p kumi --test csv_export_update
use crate::pgkit;
use pgkit::{kumi, repo, tmp, write};
use std::path::{Path, PathBuf};

const SET: [&str; 4] = ["--set", "table=customers", "--set", "owner=owner_id"];

fn copy(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap().flatten() {
        let (path, name) = (entry.path(), entry.file_name());
        if name == ".kumi" {
            continue;
        }
        if path.is_dir() {
            copy(&path, &to.join(&name));
        } else {
            std::fs::copy(&path, to.join(&name)).unwrap();
        }
    }
}

fn read(dir: &Path, file: &str) -> String {
    std::fs::read_to_string(dir.join(file)).unwrap_or_else(|e| panic!("{file}: {e}"))
}

/// The invoicing example with version 1 of the component, added from the folder that keeps it.
fn app_with_version_1(name: &str) -> (PathBuf, String, String) {
    let dir = tmp(name);
    copy(&repo().join("examples/invoicing"), &dir);
    let (v1, v2) = (repo().join("crates/kumi/tests/csv_export_v1"), repo().join("components/csv-export"));
    let mut args = vec!["add", "csv-export", "--from", v1.to_str().unwrap()];
    args.extend_from_slice(&SET);
    let (ok, out) = kumi(&dir, &args);
    assert!(ok && out.contains("kumi add: ok"), "{out}");
    assert!(read(&dir, "scripts/export_customers/rows/spec.toml").contains("route = \"GET /export/customers\"\n"));
    assert!(dir.join("static/export_customers.js").exists() && dir.join("scripts/export_customers/rows/view.html").exists());
    (dir, v1.to_str().unwrap().to_string(), v2.to_str().unwrap().to_string())
}

#[test]
fn an_app_that_left_version_1_as_it_was_updates_cleanly() {
    let (dir, _, v2) = app_with_version_1("csv-update-clean");
    let (ok, out) = kumi(&dir, &["component", "status", "csv-export", "--from", &v2]);
    assert!(ok && out.contains("csv-export 1") && out.contains("version 2 is available: `kumi component update csv-export`"), "{out}");
    assert!(out.contains("0 changed in the app"), "{out}");
    let (ok, out) = kumi(&dir, &["component", "update", "csv-export", "--from", &v2]);
    assert!(ok && out.contains("kumi component update: ok · `csv-export` is at version 2"), "{out}");
    // The two files version 2 has no use for are gone, and the script answers the file.
    assert!(out.contains("static/export_customers.js") && out.contains("scripts/export_customers/rows/view.html"), "what was removed is named:\n{out}");
    assert!(!dir.join("static/export_customers.js").exists() && !dir.join("scripts/export_customers/rows/view.html").exists());
    let spec = read(&dir, "scripts/export_customers/rows/spec.toml");
    assert!(spec.contains("route = \"GET /export/customers.csv\"") && spec.contains("file = { types = [\"text/csv\"]"), "{spec}");
    assert!(read(&dir, "scripts/export_customers/rows/body.rs").contains("FileAnswer::csv(\"customers.csv\", csv)"));
    // The reference copy and the lock are version 2's, and nothing is left to update.
    assert!(read(&dir, "components/csv-export/component.toml").contains("version = 2"));
    let (ok, out) = kumi(&dir, &["component", "status", "csv-export", "--from", &v2]);
    assert!(ok && out.contains("csv-export 2") && !out.contains("is available"), "{out}");
    let (ok, out) = kumi(&dir, &["test", "export_customers"]);
    assert!(ok, "{out}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn an_app_that_wrote_its_example_into_version_1_is_refused_with_both_versions_kept() {
    let (dir, _, v2) = app_with_version_1("csv-update-touched");
    // What version 1's README asked of every adopter: an example with a row of the app's table.
    let mine = "\n[[example]]\nname = \"my own rows\"\nseed = \"INSERT INTO users (id, email, name) VALUES (7, 'a@example.com', 'A'); INSERT INTO customers (id, owner_id, name, email, created_ms) VALUES (1, 7, 'Smith, Co', 's@example.com', 5);\"\nactor = { id = 7 }\ninput = {}\nok = { rows = 1, csv = \"id,owner_id,name,email,created_ms\\r\\n1,7,\\\"Smith, Co\\\",s@example.com,5\\r\\n\" }\n";
    let spec_file = "scripts/export_customers/rows/spec.toml";
    let touched = read(&dir, spec_file) + mine;
    write(&dir, spec_file, &touched);
    let (ok, out) = kumi(&dir, &["test", "export_customers"]);
    assert!(ok, "{out}");

    let (ok, out) = kumi(&dir, &["component", "status", "csv-export", "--from", &v2]);
    assert!(ok && out.contains("1 changed in the app (scripts/export_customers/rows/spec.toml)") && out.contains("version 2 is available"), "{out}");
    let (ok, out) = kumi(&dir, &["component", "update", "csv-export", "--from", &v2]);
    assert!(!ok && out.contains("E056") && out.contains(spec_file), "{out}");
    // Nothing of the app was changed: version 1 still runs, with the adopter's example.
    assert_eq!(read(&dir, spec_file), touched);
    assert!(dir.join("static/export_customers.js").exists() && read(&dir, "components/csv-export/component.toml").contains("version = 1"));
    // Both versions, and the one they came from, side by side.
    let side = dir.join(".kumi/component-update/csv-export").join(spec_file);
    let at = |ending: &str| std::fs::read_to_string(format!("{}.{ending}", side.display())).unwrap_or_else(|e| panic!("{ending}: {e}"));
    assert_eq!(at("yours"), touched);
    assert!(at("base").contains("route = \"GET /export/customers\"\n") && !at("base").contains("my own rows"));
    assert!(at("upstream").contains("route = \"GET /export/customers.csv\"") && at("upstream").contains("file = { types = [\"text/csv\"]"));

    // What the component's README says to do then: upstream's spec with the example written
    // again in the new form, and the update once more with `--keep` for that file.
    let again = "\n[[example]]\nname = \"my own rows\"\nseed = \"INSERT INTO users (id, email, name) VALUES (7, 'a@example.com', 'A'); INSERT INTO customers (id, owner_id, name, email, created_ms) VALUES (1, 7, 'Smith, Co', 's@example.com', 5);\"\nactor = { id = 7 }\ninput = {}\nok = {}\nfile_text_contains = [\"id,owner_id,name,email,created_ms\\r\\n1,7,\\\"Smith, Co\\\",s@example.com,5\\r\\n\"]\n";
    let settled = at("upstream") + again;
    write(&dir, spec_file, &settled);
    let (ok, out) = kumi(&dir, &["component", "update", "csv-export", "--from", &v2, "--keep", spec_file]);
    assert!(ok && out.contains("`csv-export` is at version 2"), "{out}");
    assert_eq!(read(&dir, spec_file), settled);
    assert!(!dir.join("static/export_customers.js").exists() && read(&dir, "scripts/export_customers/rows/body.rs").contains("FileAnswer::csv"));
    let (ok, out) = kumi(&dir, &["test", "export_customers"]);
    assert!(ok, "{out}");
    let _ = std::fs::remove_dir_all(&dir);
}
