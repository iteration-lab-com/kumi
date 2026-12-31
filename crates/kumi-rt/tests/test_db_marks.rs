//! The test database that goes back to its seed instead of loading it again (`Conn::mark`):
//! whatever a test does to it, the next one finds the rows, the ids and the rules that a
//! database made for that test alone has.
//!
//!   cargo test -p kumi-rt --test test_db_marks
use kumi_rt::db::{Conn, Val};
use kumi_rt::test::{TestDb, has_word};

/// Everything in the database: every table's rows, those SQLite keeps ids in among them.
fn everything(conn: &mut dyn Conn) -> String {
    let text = |v: &Val| match v {
        Val::Text(s) => s.clone(),
        v => format!("{v:?}"),
    };
    let tables = conn.query("SELECT name FROM sqlite_master WHERE type = 'table' ORDER BY name", &[]).unwrap();
    let mut out = String::new();
    for t in &tables {
        let name = text(&t[0]);
        // The search table keeps its index in tables of its own, as bytes.
        let columns = match name.strip_prefix("words_") {
            Some("data") => "id, hex(block)",
            Some("docsize") => "id, hex(sz)",
            Some("idx") => "segid, hex(term), pgno",
            _ => "*",
        };
        let mut rows: Vec<String> =
            conn.query(&format!("SELECT {columns} FROM \"{name}\""), &[]).unwrap().iter().map(|r| r.iter().map(text).collect::<Vec<_>>().join("|")).collect();
        rows.sort();
        out.push_str(&format!("{name}: {}\n", rows.join(" ; ")));
    }
    out
}

/// What a call does: in a transaction of its own, kept or undone.
fn call(t: &mut TestDb, statements: &[&str], keep: bool) -> Vec<Result<u64, String>> {
    let conn = t.env().conn;
    conn.begin(true).unwrap();
    let said = statements.iter().map(|sql| conn.exec(sql, &[]).map_err(|e| e.0)).collect();
    if keep {
        conn.commit().unwrap()
    } else {
        conn.rollback().unwrap()
    }
    said
}

/// The same steps on a database that is marked and on one that never is, with the seed loaded
/// anew before each: every answer and every row is the same.
fn same_as_plain(schema: &str, seed: &str, steps: &[(&[&str], bool)]) {
    // The thread has to see a seed twice before it marks a database with it.
    let mut marked = TestDb::open("sqlite", schema);
    let mut plain = TestDb::open("sqlite", schema);
    plain.keep_plain();
    let mut start = String::new();
    for round in 0..4 {
        for (statements, keep) in steps {
            for t in [&mut marked, &mut plain] {
                t.restart("sqlite", schema);
                t.seed_from("seed.sql", seed);
            }
            let rows = everything(&mut *marked.conn);
            assert_eq!(rows, everything(&mut *plain.conn), "round {round}, before {statements:?}");
            if start.is_empty() {
                start = rows;
            } else {
                assert_eq!(rows, start, "round {round}: not the seed any more, before {statements:?}");
            }
            assert_eq!(call(&mut marked, statements, *keep), call(&mut plain, statements, *keep), "round {round}, {statements:?}");
            assert_eq!(everything(&mut *marked.conn), everything(&mut *plain.conn), "round {round}, after {statements:?}");
            // A second call on top of the first, undone.
            assert_eq!(call(&mut marked, statements, false), call(&mut plain, statements, false), "round {round}, again {statements:?}");
            assert_eq!(everything(&mut *marked.conn), everything(&mut *plain.conn), "round {round}, after the second {statements:?}");
        }
    }
}

#[test]
fn rows_ids_triggers_and_search_tables_start_over() {
    let schema = "CREATE TABLE users (id INTEGER PRIMARY KEY, name TEXT NOT NULL UNIQUE);
        CREATE TABLE notes (id INTEGER PRIMARY KEY AUTOINCREMENT, user_id INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE, body TEXT NOT NULL);
        CREATE TABLE counts (user_id INTEGER PRIMARY KEY, n INTEGER NOT NULL) WITHOUT ROWID;
        CREATE TRIGGER notes_in AFTER INSERT ON notes BEGIN INSERT INTO counts VALUES (new.user_id, 1) ON CONFLICT (user_id) DO UPDATE SET n = n + 1; INSERT INTO words (rowid, body) VALUES (new.id, new.body); END;
        CREATE TRIGGER notes_out AFTER DELETE ON notes BEGIN UPDATE counts SET n = n - 1 WHERE user_id = old.user_id; DELETE FROM words WHERE rowid = old.id; END;
        CREATE VIRTUAL TABLE words USING fts5(body);";
    let seed = "INSERT INTO users VALUES (1, 'Ada'), (2, 'Grace'); INSERT INTO notes (user_id, body) VALUES (1, 'first words'), (2, 'other words');";
    same_as_plain(
        schema,
        seed,
        &[
            (&["INSERT INTO notes (user_id, body) VALUES (1, 'third')"], true),
            (&["DELETE FROM users WHERE id = 1", "INSERT INTO users VALUES (3, 'Ada')"], true),
            (&["DELETE FROM notes", "DELETE FROM users"], true),
            (&["UPDATE notes SET body = 'undone'", "INSERT INTO notes (user_id, body) VALUES (2, 'undone too')"], false),
            // Refused statements leave their transaction as it was, and it is kept.
            (
                &["INSERT INTO users VALUES (9, 'Grace')", "INSERT INTO notes (user_id, body) VALUES (77, 'nobody')", "INSERT INTO users VALUES (10, 'Kept')"],
                true,
            ),
        ],
    );
    let found = |t: &mut TestDb, word: &str| t.int(&format!("SELECT COUNT(*) FROM words WHERE words MATCH '{word}'"));
    let mut t = TestDb::open("sqlite", schema);
    for _ in 0..4 {
        t.restart("sqlite", schema);
        t.seed_from("seed.sql", seed);
        assert_eq!((found(&mut t, "words"), found(&mut t, "third")), (2, 0));
        call(&mut t, &["INSERT INTO notes (user_id, body) VALUES (1, 'third')"], true);
        assert_eq!((found(&mut t, "words"), found(&mut t, "third")), (2, 1));
    }
}

/// A schema or a script that ends transactions by itself, or checks at the commit, gets a
/// database whose transactions are SQLite's own, however often its seed comes back.
#[test]
fn what_a_mark_would_change_is_never_marked() {
    let schema = "CREATE TABLE a (id INTEGER PRIMARY KEY); CREATE TABLE b (id INTEGER PRIMARY KEY, a_id INTEGER NOT NULL REFERENCES a(id) DEFERRABLE INITIALLY DEFERRED);";
    let mut t = TestDb::open("sqlite", schema);
    for _ in 0..4 {
        t.restart("sqlite", schema);
        t.seed_from("seed.sql", "INSERT INTO a VALUES (1);");
        let conn = t.env().conn;
        conn.begin(true).unwrap();
        conn.exec("INSERT INTO b VALUES (1, 99)", &[]).unwrap();
        assert!(conn.commit().is_err(), "the commit takes a row that points at nothing");
        conn.rollback().unwrap();
        assert_eq!(t.int("SELECT COUNT(*) FROM b"), 0);
    }
    let schema = "CREATE TABLE a (id INTEGER PRIMARY KEY, name TEXT UNIQUE);";
    let mut t = TestDb::open("sqlite", schema);
    t.keep_plain();
    for _ in 0..4 {
        t.restart("sqlite", schema);
        t.seed_from("seed.sql", "INSERT INTO a VALUES (1, 'x');");
        let conn = t.env().conn;
        conn.begin(true).unwrap();
        conn.exec("INSERT INTO a VALUES (2, 'y')", &[]).unwrap();
        assert!(conn.exec("INSERT OR ROLLBACK INTO a VALUES (3, 'x')", &[]).is_err());
        let _ = conn.rollback();
        assert_eq!(t.int("SELECT COUNT(*) FROM a"), 1, "the conflict clause undoes the row before it and leaves the seed's");
    }
    assert!(has_word("INSERT OR rollback INTO a", &["rollback"]));
    assert!(has_word("/* a */ON CONFLICT ROLLBACK", &["rollback"]));
    for sql in [
        "SELECT 'rollback'",
        "-- rollback\nSELECT 1",
        "/* rollback */ SELECT 1",
        "SELECT \"rollback\", [rollback], `rollback`",
        "SELECT rollbacks, a_rollback",
        "SELECT 'it''s rollback'",
    ] {
        assert!(!has_word(sql, &["rollback"]), "{sql}");
    }
}

/// A seed that changes a setting or opens a transaction of its own leaves neither behind.
#[test]
fn a_seed_with_more_than_rows_reaches_only_its_own_test() {
    let schema = "CREATE TABLE a (id INTEGER PRIMARY KEY); CREATE TABLE b (id INTEGER PRIMARY KEY, a_id INTEGER NOT NULL REFERENCES a(id));";
    for _ in 0..4 {
        let mut t = TestDb::open("sqlite", schema);
        t.seed_from("an example's seed", "PRAGMA foreign_keys = OFF; INSERT INTO b VALUES (1, 99);");
        assert_eq!(t.int("SELECT COUNT(*) FROM b"), 1);
        drop(t);
        let mut t = TestDb::open("sqlite", schema);
        t.seed_from("another one", "BEGIN; INSERT INTO a VALUES (5); COMMIT;");
        assert_eq!((t.int("SELECT COUNT(*) FROM a"), t.int("SELECT COUNT(*) FROM b")), (1, 0));
        assert_eq!(call(&mut t, &["INSERT INTO b VALUES (1, 98)"], true), [Err("FOREIGN KEY constraint failed".to_string())]);
    }
}

/// Rows written with the time are the time's: a database marked at one is not another's.
#[test]
fn a_seed_with_the_clock_in_it_follows_the_clock() {
    let schema = "CREATE TABLE a (id INTEGER PRIMARY KEY, at INTEGER NOT NULL);";
    for round in 0..4 {
        for now in [1_700_000_000_000_i64, 1_800_000_000_000] {
            let mut t = TestDb::open("sqlite", schema);
            t.now_ms = now;
            t.seed_from("seed.sql", "INSERT INTO a VALUES (1, :now);");
            assert_eq!(t.int("SELECT at FROM a"), now, "round {round}");
            // The same database again, at another time.
            t.restart("sqlite", schema);
            t.now_ms = now + 1;
            t.seed_from("seed.sql", "INSERT INTO a VALUES (1, :now);");
            assert_eq!(t.int("SELECT at FROM a"), now + 1, "round {round}");
        }
    }
}

/// Another seed, more rows on top, or none at all, after a restart that kept the first one's.
#[test]
fn a_restart_promises_an_empty_database() {
    let schema = "CREATE TABLE a (id INTEGER PRIMARY KEY AUTOINCREMENT, name TEXT NOT NULL);";
    let mut t = TestDb::open("sqlite", schema);
    for round in 0..4 {
        let seed = "INSERT INTO a (name) VALUES ('one'), ('two');";
        t.restart("sqlite", schema);
        t.seed_from("seed.sql", seed);
        t.seed("INSERT INTO a (name) VALUES ('three');");
        assert_eq!(t.int("SELECT COUNT(*) FROM a"), 3, "round {round}");
        t.restart("sqlite", schema);
        assert_eq!(t.int("SELECT COUNT(*) FROM a"), 0, "round {round}: no seed was asked for");
        t.restart("sqlite", schema);
        t.seed_from("seed.sql", seed);
        t.restart("sqlite", schema);
        t.seed_from("a fixture", "INSERT INTO a (name) VALUES ('other');");
        assert_eq!((t.int("SELECT COUNT(*) FROM a"), t.int("SELECT id FROM a")), (1, 1), "round {round}: ids start over");
        t.seed_from("seed.sql", seed);
        assert_eq!(t.int("SELECT COUNT(*) FROM a"), 3, "round {round}: a second seed is added to the first");
    }
}

/// An invariant is asked again whenever a row was written, and always when its answer can
/// change by itself.
#[test]
fn invariants_are_asked_again_when_something_changed() {
    let schema = "CREATE TABLE a (id INTEGER PRIMARY KEY, n INTEGER NOT NULL);";
    let rules = [("n is never negative", "SELECT COUNT(*) FROM a WHERE n < 0", 0)];
    let mut t = TestDb::open("sqlite", schema);
    for _ in 0..4 {
        t.restart("sqlite", schema);
        t.seed_from("seed.sql", "INSERT INTO a VALUES (1, 1);");
        assert!(t.broken(&rules).is_none());
        // Undone and refused calls leave nothing to look at; a kept one is looked at.
        call(&mut t, &["UPDATE a SET n = -1"], false);
        assert!(t.broken(&rules).is_none());
        call(&mut t, &["INSERT INTO a VALUES (1, 2)"], true);
        assert!(t.broken(&rules).is_none());
        call(&mut t, &["UPDATE a SET n = -1"], true);
        assert!(t.broken(&rules).is_some_and(|b| b.contains("n is never negative")));
        // Back at the seed it holds again, and a seed that breaks it is found.
        t.restart("sqlite", schema);
        t.seed_from("seed.sql", "INSERT INTO a VALUES (1, 1);");
        assert!(t.broken(&rules).is_none());
        t.restart("sqlite", schema);
        t.seed_from("a bad seed", "INSERT INTO a VALUES (1, -5);");
        assert!(t.broken(&rules).is_some());
    }
    // Rows that hold after a change say nothing about the seed they came from.
    for round in 0..4 {
        let mut t = TestDb::open("sqlite", schema);
        t.seed_from("a bad seed", "INSERT INTO a VALUES (1, -5);");
        call(&mut t, &["UPDATE a SET n = 5"], true);
        assert!(t.broken(&rules).is_none());
        t.restart("sqlite", schema);
        t.seed_from("a bad seed", "INSERT INTO a VALUES (1, -5);");
        assert!(t.broken(&rules).is_some(), "round {round}");
    }
    // `total_changes()` moves with every row written on the connection: a rule about something
    // that is not in the database is never taken from memory.
    t.restart("sqlite", schema);
    t.seed_from("seed.sql", "INSERT INTO a VALUES (1, 1);");
    let odd = [("a coin", "SELECT abs(random()) % 2", 0)];
    let fell = (0..64).filter(|_| t.broken(&odd).is_some()).count();
    assert!((1..64).contains(&fell), "{fell} of 64");
}
