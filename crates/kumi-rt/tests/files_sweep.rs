//! The sweep and a call that keeps bytes the store already has: what must hold between a
//! `keep` and the commit of its row. One process with one store, as `files_store.rs`.
#[path = "../../kumi/tests/tmpkit/mod.rs"]
mod tmpkit;

use kumi_rt::db::{Conn, Dialect};
use kumi_rt::files::{self, File, Files, Folder};
use kumi_rt::sqlite::Sqlite;
use std::time::{Duration, SystemTime};

fn age(path: &std::path::Path, by: Duration) {
    std::fs::File::options().write(true).open(path).unwrap().set_modified(SystemTime::now() - by).unwrap();
}

/// One store for the process, so one test: its parts run one after the other.
#[test]
fn bytes_that_are_kept_again() {
    let dir = tmpkit::own(std::env::temp_dir().join(format!("kumi-files-sweep-{}", std::process::id())));
    files::configure(Box::new(Folder::open(&dir).unwrap()), "a secret for this test");
    are_not_swept_before_their_row_is_committed(&dir);
    are_written_again(&dir);
}

/// Bytes left unnamed by a failed call, kept again by a new call, were still "old" until
/// that call committed: the hourly sweep in between removed them, and the row then named
/// bytes that were gone.
fn are_not_swept_before_their_row_is_committed(dir: &std::path::Path) {
    let mut c = Sqlite::memory();
    c.batch(&kumi_rt::sysschema::system_schema(Dialect::Sqlite)).unwrap();

    // Kept once by a call whose row was never committed, two hours ago.
    let file = File::test("report.pdf", "application/pdf", b"%PDF-1.7 the same bytes as before");
    Files::new(1, "docs/add").keep(&file).unwrap();
    let path = dir.join(&file.sha256[..2]).join(&file.sha256);
    age(&path, Duration::from_secs(7200));
    // The same file again, by a call that is about to commit, and the hourly sweep comes by.
    let mut call = Files::new(2, "docs/add");
    call.keep(&file).unwrap();
    let swept = files::sweep_old(&mut c).unwrap();
    c.begin(true).unwrap();
    files::flush(&mut c, 1_000, &call.kept, &call.forgotten).unwrap();
    c.commit().unwrap();
    assert!(path.exists(), "a committed row of kumi_files names bytes that are gone: the sweep removed {swept} file(s) between keep and commit");
    assert_eq!(std::fs::read(&path).unwrap(), b"%PDF-1.7 the same bytes as before");

    // Bytes that stay unnamed are still swept when their hour is over.
    let lost = File::test("lost.bin", "application/octet-stream", b"nobody committed this");
    Files::new(3, "docs/add").keep(&lost).unwrap();
    let lost_path = dir.join(&lost.sha256[..2]).join(&lost.sha256);
    age(&lost_path, Duration::from_secs(7200));
    assert_eq!(files::sweep_old(&mut c).unwrap(), 1);
    assert!(!lost_path.exists() && path.exists());
}

/// Keeping bytes the store has takes the same steps as keeping bytes it has not: they are
/// written again. (A store that answered "there already" at once told whoever timed an
/// upload that somebody had kept exactly those bytes.) Seen here by what it leaves: a file
/// in the store that was damaged is whole again after the same bytes are kept once more.
fn are_written_again(dir: &std::path::Path) {
    let file = File::test("notes.txt", "text/plain", b"the bytes of a document somebody else kept first");
    Files::new(4, "docs/add").keep(&file).unwrap();
    let path = dir.join(&file.sha256[..2]).join(&file.sha256);
    std::fs::write(&path, b"cut short").unwrap();
    age(&path, Duration::from_secs(600));
    Files::new(5, "docs/add").keep(&file).unwrap();
    assert_eq!(std::fs::read(&path).unwrap(), b"the bytes of a document somebody else kept first");
    let put = std::fs::metadata(&path).unwrap().modified().unwrap().elapsed().unwrap();
    assert!(put < Duration::from_secs(60), "kept again {put:?} ago by the file's own time");
    // Nothing is left of the writing.
    assert_eq!(std::fs::read_dir(dir.join("tmp")).unwrap().count(), 0);
}
