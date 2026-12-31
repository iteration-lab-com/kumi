//! Kept files and their rows: what a call that keeps a file leaves behind, and what the
//! sweep removes. One process with one store, which is why this is a test file of its own.
#[path = "../../kumi/tests/tmpkit/mod.rs"]
mod tmpkit;

use kumi_rt::db::{Conn, Dialect, Val};
use kumi_rt::files::{self, File, Files, Folder};
use kumi_rt::sqlite::Sqlite;
use std::time::Duration;

fn count(c: &mut dyn Conn, sql: &str) -> i64 {
    match c.query(sql, &[]).unwrap().first().and_then(|r| r.first()) {
        Some(Val::Int(n)) => *n,
        other => panic!("{sql}: {other:?}"),
    }
}

#[test]
fn bytes_are_put_before_their_row_and_swept_when_no_row_names_them() {
    let dir = tmpkit::own(std::env::temp_dir().join(format!("kumi-files-store-{}", std::process::id())));
    files::configure(Box::new(Folder::open(&dir).unwrap()), "a secret for this test");
    let mut c = Sqlite::memory();
    c.batch(&kumi_rt::sysschema::system_schema(Dialect::Sqlite)).unwrap();
    let on_disk = || {
        let mut n = 0;
        for shelf in std::fs::read_dir(&dir).unwrap().flatten().filter(|e| e.file_name() != "tmp") {
            n += std::fs::read_dir(shelf.path()).unwrap().count();
        }
        n
    };

    // A call keeps two files, one of them twice, and commits.
    let (a, b) = (File::test("a.txt", "text/plain", b"first"), File::test("b.png", "image/png", b"\x89PNG\r\n\x1a\nsecond"));
    let mut call = Files::new(7, "docs/add");
    let ids = [call.keep(&a).unwrap(), call.keep(&b).unwrap(), call.keep(&a).unwrap()];
    assert!(ids.iter().all(|id| (1..1i64 << 53).contains(id)) && ids[0] != ids[1] && ids[0] != ids[2], "{ids:?}");
    // The same call on the same seed gives the same ids: a test sees the same output twice.
    let mut again = Files::new(7, "docs/add");
    assert_eq!(again.keep(&a).unwrap(), ids[0]);
    assert_eq!(on_disk(), 2, "the bytes are in the store before any row is, and the same bytes once");
    c.begin(true).unwrap();
    files::flush(&mut c, 1_000, &call.kept, &call.forgotten).unwrap();
    c.commit().unwrap();
    assert_eq!(count(&mut c, "SELECT COUNT(*) FROM kumi_files WHERE script = 'docs/add' AND kept_ms = 1000"), 3);
    assert_eq!(count(&mut c, "SELECT COUNT(*) FROM kumi_files WHERE name = 'b.png' AND type = 'image/png' AND size = 14"), 1);

    // A call that keeps a file and fails leaves bytes that no row names.
    let orphan = File::test("lost.bin", "application/octet-stream", b"nobody committed this");
    Files::new(8, "docs/add").keep(&orphan).unwrap();
    assert_eq!(on_disk(), 3);
    // Young bytes are left alone: their call may be about to commit.
    assert_eq!(files::sweep_old(&mut c).unwrap(), 0);
    assert_eq!(on_disk(), 3);
    // Old ones go, and only the ones no row names.
    assert_eq!(files::sweep(&mut c, Duration::ZERO).unwrap(), 1);
    assert_eq!(on_disk(), 2);

    // Forgetting one of two rows for the same bytes keeps the bytes; forgetting the other frees them.
    let mut forget = Files::new(9, "docs/forget");
    forget.forget(ids[0]);
    forget.forget(123_456);
    c.begin(true).unwrap();
    files::flush(&mut c, 2_000, &forget.kept, &forget.forgotten).unwrap();
    c.commit().unwrap();
    assert_eq!(files::sweep(&mut c, Duration::ZERO).unwrap(), 0);
    let mut forget = Files::new(10, "docs/forget");
    forget.forget(ids[2]);
    c.begin(true).unwrap();
    files::flush(&mut c, 3_000, &forget.kept, &forget.forgotten).unwrap();
    c.commit().unwrap();
    assert_eq!(files::sweep(&mut c, Duration::ZERO).unwrap(), 1);
    assert_eq!((on_disk(), count(&mut c, "SELECT COUNT(*) FROM kumi_files")), (1, 1));
    // Nothing of an upload's own name is anywhere on the disk.
    for shelf in std::fs::read_dir(&dir).unwrap().flatten() {
        for f in std::fs::read_dir(shelf.path()).unwrap().flatten() {
            let name = f.file_name().to_string_lossy().into_owned();
            assert!(name.len() == 64 && name.bytes().all(|b| b.is_ascii_hexdigit()), "{name}");
        }
    }
}
