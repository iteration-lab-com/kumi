//! `kumi test --quick` and `kumi engines` on a PostgreSQL app: the interpreter runs examples
//! and property tests directly against private scratch schemas on the local PostgreSQL server
//! and agrees call-for-call with compiled tests.
//!
//!   cargo test -p kumi --test quick_pg -- --nocapture
use crate::pgkit;
use pgkit::*;
use std::path::Path;

fn copy(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for e in std::fs::read_dir(from).unwrap().flatten() {
        let (src, dst) = (e.path(), to.join(e.file_name()));
        if e.file_name() == ".kumi" {
            continue;
        }
        if src.is_dir() { copy(&src, &dst) } else { std::fs::copy(&src, &dst).map(|_| ()).unwrap() }
    }
}

#[test]
fn quick_and_engines_run_on_a_postgres_app_with_full_parity() {
    let Some(pg) = Pg::start("quick-pg") else { return };
    let dir = tmp("quick-pg-invoicing");
    copy(&repo().join("examples/invoicing-pg"), &dir);

    // 1. `kumi test --quick --fresh` runs the interpreter directly against PostgreSQL.
    let (ok, out) = pg.kumi(&dir, &["test", "--quick", "--fresh"]);
    assert!(ok, "quick --fresh failed on invoicing-pg:\n{out}");
    assert!(out.contains("behaved as the spec says in kumi's interpreter") && out.contains("kumi test --quick: ok"), "{out}");

    // 2. JSON event reports the interpreter ran on Postgres.
    let (ok, out) = pg.kumi(&dir, &["test", "--quick", "--json"]);
    assert!(ok, "quick --json failed:\n{out}");
    assert!(out.contains("\"event\":\"interpreter\"") && out.contains("\"ok\":true") && out.contains("\"scripts_run\":24"), "{out}");

    // 3. `kumi engines --json` proves exact call-by-call parity across all 24 interpreted Postgres scripts (~1,650 calls)!
    let (_ok, out) = pg.kumi(&dir, &["engines", "--json"]);
    assert!(out.contains("\"scripts_identical\":24") && out.contains("\"different\":[]"), "engine divergence on Postgres:\n{out}");

    // 4. A broken script is caught immediately by the interpreter in `kumi test --quick`.
    let body = dir.join("scripts/invoices/void/body.rs");
    let text = std::fs::read_to_string(&body).unwrap();
    assert!(text.contains("cx.db.mark_void(invoice.id)?;"), "{text}");
    std::fs::write(&body, text.replace("cx.db.mark_void(invoice.id)?;", "")).unwrap();
    let (ok, out) = pg.kumi(&dir, &["test", "--quick", "invoices"]);
    assert!(!ok && out.contains("invoices/void") && out.contains("failed"), "{out}");

    let _ = std::fs::remove_dir_all(dir);
}
