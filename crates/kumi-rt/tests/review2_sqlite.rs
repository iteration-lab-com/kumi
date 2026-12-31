//! The SQLite write path, as a review found it wanting: each test is the reproduction of a
//! finding that is fixed, kept so it stays fixed.
#[path = "../../kumi/tests/tmpkit/mod.rs"]
mod tmpkit;
use kumi_rt::db::{Backend, Val};
use kumi_rt::sqlite::SqliteBackend;

fn db(name: &str) -> (std::path::PathBuf, SqliteBackend) {
    let dir = tmpkit::own(std::env::temp_dir().join(format!("kumi-review2-{}-{name}", std::process::id())));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("app.db");
    let backend = SqliteBackend::new(path.to_str().unwrap(), &[("notes", &["owner_id"])]);
    let mut setup = backend.connect_for_setup().unwrap();
    setup.batch("CREATE TABLE notes (id INTEGER PRIMARY KEY, owner_id INTEGER NOT NULL, body TEXT NOT NULL)").unwrap();
    (dir, backend)
}

/// Steps: exactly what the worker does with a job's connection (`worker.rs`, `start_run` and
/// `pass`): the job's transaction commits (`run::finish`), then `start_run` calls
/// `conn.rollback()` ("whatever the script left open is undone before the connection goes
/// anywhere"), then `pass` publishes `ran.conn.take_topics()`. On SQLite `Sqlite::rollback`
/// starts by clearing the connection's topics, which by then hold what the commit touched. So
/// nothing is published and a live page that watches a table a job writes is not refreshed.
/// (An HTTP call is not affected: `run_route` takes the topics before `Shared::put` rolls back.)
#[test]
fn topics_of_a_committed_transaction_survive_the_rollback_that_follows() {
    let (dir, backend) = db("job-topics");
    let mut conn = backend.connect().unwrap();
    conn.begin(true).unwrap();
    conn.exec("INSERT INTO notes (owner_id, body) VALUES (?1, ?2)", &[Val::Int(7), "from a job".into()]).unwrap();
    conn.commit().unwrap();
    // worker.rs, start_run: `let _ = conn.rollback();` before the connection is handed back.
    conn.rollback().unwrap();
    // worker.rs, pass: `s.hub.publish(&ran.conn.take_topics());`
    let topics = conn.take_topics();
    drop(conn);
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(topics, ["notes", "notes.owner_id=7"], "the commit's topics were cleared by the rollback that followed it");
}

#[test]
fn a_reader_keeps_its_snapshot_across_a_wal_write_then_sees_the_checkpoint() {
    let (dir, backend) = db("read-snapshot");
    let mut writer = backend.connect().unwrap();
    // Cross the threshold for mapping pages before opening the reader.
    writer.batch("INSERT INTO notes VALUES (1, 42, 'original'); CREATE TABLE padding (data BLOB); INSERT INTO padding VALUES (zeroblob(8388608))").unwrap();
    assert_eq!(writer.query("PRAGMA wal_checkpoint(TRUNCATE)", &[]).unwrap()[0][0], Val::Int(0));
    let mut reader = backend.connect().unwrap();
    // A reader maps the file once it is busy.
    for _ in 0..20 {
        reader.begin(false).unwrap();
        reader.query("SELECT id FROM notes", &[]).unwrap();
        reader.commit().unwrap();
    }
    // Compare against what this SQLite build supports, including a VFS with no mapping.
    let mut setup = backend.connect_for_setup().unwrap();
    let mapping = "PRAGMA main.mmap_size";
    assert_eq!(writer.query(mapping, &[]).unwrap(), setup.query(mapping, &[]).unwrap());
    setup.batch("PRAGMA main.mmap_size=33554432").unwrap();
    assert_eq!(reader.query(mapping, &[]).unwrap(), setup.query(mapping, &[]).unwrap());
    drop(setup);
    let read = "SELECT body FROM notes WHERE id = 1";
    reader.begin(false).unwrap();
    assert_eq!(reader.query(read, &[]).unwrap(), [vec![Val::from("original")]]);
    writer.exec("UPDATE notes SET body = 'committed' WHERE id = 1", &[]).unwrap();
    assert_eq!(reader.query(read, &[]).unwrap(), [vec![Val::from("original")]]);
    reader.commit().unwrap();
    assert_eq!(reader.query(read, &[]).unwrap(), [vec![Val::from("committed")]]);
    assert_eq!(writer.query("PRAGMA wal_checkpoint(TRUNCATE)", &[]).unwrap()[0][0], Val::Int(0));
    assert_eq!(reader.query(read, &[]).unwrap(), [vec![Val::from("committed")]]);
    drop((reader, writer, backend));
    std::fs::remove_dir_all(dir).unwrap();
}
