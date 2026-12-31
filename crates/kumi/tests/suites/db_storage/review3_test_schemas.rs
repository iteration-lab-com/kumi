//! A test holds one database at a time, on PostgreSQL too. When a property test starts over
//! it used to take its next schema before it gave the one it had back: every test needed two
//! for a moment. A run of one test at a time then made a second schema where one is enough
//! (which is what this counts), and as many tests as a binary may make schemas, starting
//! over together, each held one and waited for a second for ever.
use crate::pgkit;
use pgkit::*;
use std::path::{Path, PathBuf};

fn example_copy(name: &str) -> PathBuf {
    let dir = tmp(name);
    fn copy(from: &Path, to: &Path) {
        std::fs::create_dir_all(to).unwrap();
        for e in std::fs::read_dir(from).unwrap().flatten() {
            let (src, dst) = (e.path(), to.join(e.file_name()));
            if e.file_name() == ".kumi" {
                continue;
            } else if src.is_dir() {
                copy(&src, &dst);
            } else {
                std::fs::copy(&src, &dst).unwrap();
            }
        }
    }
    copy(&repo().join("examples/invoicing-pg"), &dir);
    dir
}

#[test]
fn a_run_of_one_test_at_a_time_needs_one_schema() {
    let Some(pg) = Pg::start("review3-schemas") else { return };
    let dir = example_copy("review3-schemas-app");
    let schemas = |pg: &Pg| {
        let mut c = pg.connect(None);
        int(&mut c, "SELECT COUNT(*) FROM pg_namespace WHERE nspname LIKE 'kumi\\_t\\_%'")
    };
    assert_eq!(schemas(&pg), 0, "a new server has test schemas");
    // One shard, one test at a time, on a server with nothing to take: at most two schemas
    // (one for the preliminary interpreter thread and one for the compiled test binary) and
    // each property sequence reuses its schema rather than leaking a new one per sequence.
    let (ok, out) = pg.kumi_with(&dir, &["test", "--fresh", "auth"], &[("RUST_TEST_THREADS", "1")]);
    assert!(ok, "{out}");
    assert!(schemas(&pg) <= 2, "one test at a time made {} schemas (expected <= 2)", schemas(&pg));
    // And four at a time, which is as many schemas as a binary may make: they all end.
    let (ok, out) = pg.kumi_with(&dir, &["test", "--fresh", "invoices"], &[("RUST_TEST_THREADS", "4")]);
    assert!(ok, "{out}");
    assert!(schemas(&pg) <= 4, "four tests at a time made {} schemas", schemas(&pg));
}
