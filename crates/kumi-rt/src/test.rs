//! Support for generated tests: a private database per test (SQLite: in memory; PostgreSQL:
//! a schema of its own, see `pg` below), invariant checks, and input generators for property tests.
use crate::db::Dialect;
use crate::db::{Conn, Val};
use crate::run::{Env, RequestMeta, Rng};
use crate::sqlite::Sqlite;

pub const TEST_NOW_MS: i64 = 1_800_000_000_000;

/// Override the PostgreSQL URL used by `TestDb::open("postgres", ...)` inside the current process
/// (used by the in-process interpreter without mutating process environment variables).
pub fn set_pg_url(url: Option<String>) {
    pg::set_url(url);
}

/// Runtime-loaded `[input]` numeric/length bounds for dev `kumi test` runs.
/// Format of `KUMI_TEST_BOUNDS`: `script_id:field:min=123;script_id:field:max=456;...`.
/// Release builds bake bounds as compile-time constants and never call this.
pub fn bound(key: &str, default: i64) -> i64 {
    static MAP: std::sync::OnceLock<std::collections::HashMap<String, i64>> = std::sync::OnceLock::new();
    let map = MAP.get_or_init(|| {
        let mut m = std::collections::HashMap::new();
        if let Ok(raw) = std::env::var("KUMI_TEST_BOUNDS") {
            for entry in raw.split(';') {
                if let Some((k, v)) = entry.split_once('=')
                    && let Ok(n) = v.parse::<i64>()
                {
                    m.insert(k.to_string(), n);
                }
            }
        }
        m
    });
    map.get(key).copied().unwrap_or(default)
}

pub struct TestDb {
    pub conn: Box<dyn Conn>,
    pub now_ms: i64,
    /// The body of the request the next call is made with, for a script that reads a signed
    /// webhook's payload. Empty unless an example sets it.
    pub body: Vec<u8>,
    /// Opt-in request metadata for the next call (`[effects] request_meta = true`).
    pub meta: RequestMeta,
    /// Staged incoming cookies for the next call (`[[example]] cookies = { ... }`).
    pub cookies: Vec<(String, String)>,
    /// Optional API key metadata staged for an example (`api_key = { id = 1, scope = "write" }`).
    pub api_key: Option<crate::run::ApiKey>,
    /// Kind of refused credential staged for an example (`Some("api_key")` or `Some("jwt")`).
    pub auth_refused: Option<&'static str>,
    calls: u64,
    /// On PostgreSQL: the statement that moves every sequence past the ids a seed gave.
    sync: Option<String>,
    /// Rows were seeded and that statement has not run since.
    seeded: bool,
    /// On SQLite, once worked out: the statements that empty every table, or nothing when
    /// the database has to be made anew instead (see `restart`).
    empty: Option<Option<String>>,
    /// Hash of `schema.sql` for in-memory SQLite template caching.
    schema_hash: Option<[u8; 32]>,
    /// True while this in-memory SQLite DB still holds only its fresh schema (before any writes).
    clean_sqlite: bool,
    /// True when this SQLite DB has `sqlite_sequence` (AUTOINCREMENT tables).
    has_sqlite_sequence: bool,
    /// True while this SQLite DB can be recycled into the thread-local idle slot on `Drop`.
    can_recycle: bool,
    /// True once a seed ran DDL (`DROP`/`ALTER`/`CREATE`/`RENAME`), so this DB/schema must be
    /// discarded instead of recycled or reset in place.
    ddl_tainted: bool,
    /// On SQLite: the seed this database was marked after (`Conn::mark`). Going back to the
    /// mark takes the place of emptying the tables and loading the seed again.
    mark: Option<Mark>,
    /// Restarted by going back to the mark: the seed's rows are in, and nobody has asked for
    /// them yet. Loading that seed is then nothing; anything else first empties the tables.
    at_mark: bool,
    /// Never mark: see `keep_plain`.
    plain: bool,
    /// The count of rows written (`Conn::changes`) when every invariant last held, and which
    /// invariants those were. While the count stands still they hold.
    held: Option<(u64, u64)>,
    /// The invariants last asked about (where the slice is, and `invariants_key` of it).
    asked: Option<((usize, usize), Option<u64>)>,
}

/// The rows a test database goes back to.
struct Mark {
    seed: String,
    /// What its `:now` and `:today` were written with (`seed_clock`).
    clock: Option<i64>,
    /// The invariants known to hold for exactly these rows.
    held: Option<u64>,
    /// The connection's count of written rows when it was last at the mark.
    changes: u64,
}

/// Split a SQL script into top-level `;`-separated statements, respecting single/double quotes,
/// `--` line comments, nested `/* ... */` block comments, and `$tag$...$tag$` dollar-quoted blocks.
fn split_sql_statements(sql: &str) -> Vec<&str> {
    let b = sql.as_bytes();
    let mut out = Vec::new();
    let mut start = 0usize;
    let mut i = 0usize;
    while i < b.len() {
        match b[i] {
            b'\'' => {
                i += 1;
                while i < b.len() {
                    if b[i] == b'\'' {
                        i += 1;
                        if b.get(i) == Some(&b'\'') {
                            i += 1;
                        } else {
                            break;
                        }
                    } else {
                        i += 1;
                    }
                }
            }
            b'"' => {
                i += 1;
                while i < b.len() {
                    if b[i] == b'"' {
                        i += 1;
                        if b.get(i) == Some(&b'"') {
                            i += 1;
                        } else {
                            break;
                        }
                    } else {
                        i += 1;
                    }
                }
            }
            b'-' if b.get(i + 1) == Some(&b'-') => {
                i += 2;
                while i < b.len() && b[i] != b'\n' {
                    i += 1;
                }
            }
            b'/' if b.get(i + 1) == Some(&b'*') => {
                let mut depth = 1usize;
                i += 2;
                while i < b.len() && depth > 0 {
                    if b[i] == b'/' && b.get(i + 1) == Some(&b'*') {
                        depth += 1;
                        i += 2;
                    } else if b[i] == b'*' && b.get(i + 1) == Some(&b'/') {
                        depth -= 1;
                        i += 2;
                    } else {
                        i += 1;
                    }
                }
            }
            b'$' => {
                let tag_start = i;
                let mut j = i + 1;
                while j < b.len() && (b[j].is_ascii_alphanumeric() || b[j] == b'_') {
                    j += 1;
                }
                if b.get(j) == Some(&b'$') {
                    let tag = &sql[tag_start..=j];
                    i = j + 1;
                    if let Some(end) = sql[i..].find(tag) {
                        i += end + tag.len();
                    } else {
                        i = b.len();
                    }
                } else {
                    i += 1;
                }
            }
            b';' => {
                let stmt = sql[start..i].trim();
                if !stmt.is_empty() {
                    out.push(stmt);
                }
                i += 1;
                start = i;
            }
            _ => i += 1,
        }
    }
    let tail = sql[start..].trim();
    if !tail.is_empty() {
        out.push(tail);
    }
    out
}

/// What the statements of a seed do, as far as the database it runs on has to know.
#[derive(Clone, Copy, PartialEq, Debug)]
enum SeedKind {
    /// Only rows: every statement is an INSERT, REPLACE, UPDATE, DELETE, SELECT or WITH.
    Rows,
    /// Something else that leaves the schema as it is: a PRAGMA, a transaction of its own.
    Other,
    /// It changes the schema: a top-level `DROP`, `ALTER`, `CREATE` or `RENAME`.
    Ddl,
}

/// The kind of `sql`, ignoring comments and string literals.
fn seed_kind(sql: &str) -> SeedKind {
    let mut kind = SeedKind::Rows;
    for stmt in split_sql_statements(sql) {
        let b = stmt.as_bytes();
        let mut i = 0usize;
        while i < b.len() {
            if b[i].is_ascii_whitespace() {
                i += 1;
            } else if b[i] == b'-' && b.get(i + 1) == Some(&b'-') {
                i += 2;
                while i < b.len() && b[i] != b'\n' {
                    i += 1;
                }
            } else if b[i] == b'/' && b.get(i + 1) == Some(&b'*') {
                let mut depth = 1usize;
                i += 2;
                while i < b.len() && depth > 0 {
                    if b[i] == b'/' && b.get(i + 1) == Some(&b'*') {
                        depth += 1;
                        i += 2;
                    } else if b[i] == b'*' && b.get(i + 1) == Some(&b'/') {
                        depth -= 1;
                        i += 2;
                    } else {
                        i += 1;
                    }
                }
            } else {
                break;
            }
        }
        let kw_start = i;
        while i < b.len() && (b[i].is_ascii_alphabetic() || b[i] == b'_') {
            i += 1;
        }
        let kw = &stmt[kw_start..i];
        let is = |words: &[&str]| words.iter().any(|w| kw.eq_ignore_ascii_case(w));
        if is(&["DROP", "ALTER", "CREATE", "RENAME"]) {
            return SeedKind::Ddl;
        }
        if !kw.is_empty() && !is(&["INSERT", "REPLACE", "UPDATE", "DELETE", "SELECT", "WITH"]) {
            kind = SeedKind::Other;
        }
    }
    kind
}

/// What `invariants` ask, as one number; nothing when an answer may change while no row does
/// (the time, a random number), so that they have to be asked again every time.
fn invariants_key(invariants: &[(&str, &str, i64)]) -> Option<u64> {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    for (_, sql, want) in invariants {
        let bare: String = sql.chars().filter(|c| !c.is_whitespace()).collect::<String>().to_ascii_lowercase();
        // `random()`, `date()`, `unixepoch()`, `changes()`: a function of nothing in the database.
        if ["()", "'now'", "current_", "strftime"].iter().any(|w| bare.contains(w)) {
            return None;
        }
        (sql, want).hash(&mut h);
    }
    Some(h.finish())
}

impl Drop for TestDb {
    fn drop(&mut self) {
        if std::thread::panicking() {
            return;
        }
        let Some(key) = self.schema_hash else { return };
        if let Some(mark) = self.mark.take() {
            // Its seed is one that comes back: the database waits for it with the rows in.
            if !self.ddl_tainted && self.conn.back_to_mark() {
                let conn = std::mem::replace(&mut self.conn, Box::new(Sqlite::memory()));
                let mark = Mark { changes: conn.changes().unwrap_or(0), ..mark };
                park_marked(MarkedSqlite { key, conn, has_seq: self.has_sqlite_sequence, mark });
            }
            return;
        }
        if !self.can_recycle || self.conn.rollback().is_err() || !self.clear_dirty() {
            return;
        }
        let conn = std::mem::replace(&mut self.conn, Box::new(Sqlite::memory()));
        park_empty(RecycledSqlite { key, conn, has_seq: self.has_sqlite_sequence });
    }
}

/// Keep an empty database for the thread's next test, unless one is waiting already.
fn park_empty(db: RecycledSqlite) {
    let _ = IDLE_SQLITE_TEST_DB.try_with(|cell| {
        let mut slot = cell.borrow_mut();
        if slot.is_none() {
            *slot = Some(db);
        }
    });
}

/// A database at the mark after its seed, waiting for the thread's next test that loads that seed.
struct MarkedSqlite {
    key: [u8; 32],
    conn: Box<dyn Conn>,
    has_seq: bool,
    mark: Mark,
}

/// How many of them a thread keeps: the seeds tests share are the app's own and a few fixtures.
const MARKED_KEPT: usize = 3;

fn park_marked(db: MarkedSqlite) {
    let _ = MARKED_SQLITE_TEST_DBS.try_with(|cell| {
        let mut kept = cell.borrow_mut();
        if kept.len() >= MARKED_KEPT {
            kept.remove(0);
        }
        kept.push(db);
    });
}

/// The thread's database that holds the rows of `seed` and nothing else, if there is one.
fn take_marked(key: &[u8; 32], seed: &str, clock: Option<i64>) -> Option<MarkedSqlite> {
    MARKED_SQLITE_TEST_DBS.with(|cell| {
        let mut kept = cell.borrow_mut();
        let at = kept.iter().position(|m| &m.key == key && m.mark.clock == clock && m.mark.seed == seed)?;
        Some(kept.remove(at))
    })
}

/// True from the second time on that the thread loads this seed into an empty database: it is
/// one that tests share, and worth marking. An example's own rows are loaded once, and the
/// database they were loaded into is emptied for the next test instead.
fn seen_before(key: &[u8; 32], seed: &str, clock: Option<i64>) -> bool {
    use std::hash::{Hash, Hasher};
    const REMEMBERED: usize = 64;
    let mut h = std::collections::hash_map::DefaultHasher::new();
    (key, seed, clock).hash(&mut h);
    let this = h.finish();
    SEEDS_SEEN.with(|cell| {
        let mut seen = cell.borrow_mut();
        if seen.contains(&this) {
            return true;
        }
        if seen.len() >= REMEMBERED {
            seen.pop_front();
        }
        seen.push_back(this);
        false
    })
}

/// The time the rows of `seed` depend on, when they do.
fn seed_clock(seed: &str, now_ms: i64) -> Option<i64> {
    (seed.contains(":now") || seed.contains(":today")).then_some(now_ms)
}

/// What a schema's text says about its databases. Tests of one app ask for the same one every time.
#[derive(Clone, Copy)]
struct SchemaFacts {
    key: [u8; 32],
    /// They may be marked: see `Conn::mark` for what a mark changes.
    may_mark: bool,
}

fn schema_facts(schema: &str) -> SchemaFacts {
    LAST_SCHEMA.with(|cell| {
        let mut last = cell.borrow_mut();
        match last.as_ref() {
            Some((text, facts)) if text == schema => *facts,
            _ => {
                let facts = SchemaFacts { key: crate::sha::sha256(schema.as_bytes()), may_mark: !has_word(schema, &["deferred", "deferrable", "rollback"]) };
                *last = Some((schema.to_string(), facts));
                facts
            }
        }
    })
}

/// Whether one of `words` (in small letters) stands in `sql` as a word of its own, outside
/// texts, quoted names and comments. `kumi` asks it of a script's queries: `keep_plain`.
pub fn has_word(sql: &str, words: &[&str]) -> bool {
    let b = sql.as_bytes();
    let mut i = 0;
    while i < b.len() {
        // The end of what starts at `i`, when that is something to step over.
        let past = |from: usize, end: &[u8]| (from..b.len()).find(|&k| b[k..].starts_with(end)).map_or(b.len(), |k| k + end.len());
        match b[i] {
            // A doubled quote inside is two texts in a row, which comes to the same.
            q @ (b'\'' | b'"' | b'`') => i = past(i + 1, &[q]),
            b'[' => i = past(i + 1, b"]"),
            b'-' if b.get(i + 1) == Some(&b'-') => i = past(i + 2, b"\n"),
            b'/' if b.get(i + 1) == Some(&b'*') => i = past(i + 2, b"*/"),
            c if c.is_ascii_alphanumeric() || c == b'_' || c >= 0x80 => {
                let start = i;
                while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'_' || b[i] >= 0x80) {
                    i += 1;
                }
                if words.iter().any(|w| w.as_bytes().eq_ignore_ascii_case(&b[start..i])) {
                    return true;
                }
            }
            _ => i += 1,
        }
    }
    false
}

struct SqliteTemplate {
    db: Sqlite,
    can_dirty_reset: bool,
    has_sqlite_sequence: bool,
}

type SchemaTemplates = std::sync::Mutex<std::collections::HashMap<[u8; 32], SqliteTemplate>>;

fn sqlite_schema_templates() -> &'static SchemaTemplates {
    static CACHE: std::sync::OnceLock<SchemaTemplates> = std::sync::OnceLock::new();
    CACHE.get_or_init(Default::default)
}

struct RecycledSqlite {
    key: [u8; 32],
    conn: Box<dyn Conn>,
    has_seq: bool,
}

thread_local! {
    static LOCAL_SCHEMA_TEMPLATES: std::cell::RefCell<std::collections::HashMap<[u8; 32], SqliteTemplate>> =
        std::cell::RefCell::new(std::collections::HashMap::new());
    /// One already-initialized, clean in-memory SQLite test DB parked on this thread between
    /// sequential tests so large schemas (1,000+ tables) skip `sqlite3_backup` page copies.
    static IDLE_SQLITE_TEST_DB: std::cell::RefCell<Option<RecycledSqlite>> =
        const { std::cell::RefCell::new(None) };
    /// Databases that hold a shared seed, the one used last at the end.
    static MARKED_SQLITE_TEST_DBS: std::cell::RefCell<Vec<MarkedSqlite>> = const { std::cell::RefCell::new(Vec::new()) };
    static SEEDS_SEEN: std::cell::RefCell<std::collections::VecDeque<u64>> = const { std::cell::RefCell::new(std::collections::VecDeque::new()) };
    static LAST_SCHEMA: std::cell::RefCell<Option<(String, SchemaFacts)>> = const { std::cell::RefCell::new(None) };
}

fn sqlite_open_cached(schema: &str) -> (Sqlite, [u8; 32], bool) {
    let key = schema_facts(schema).key;
    // Fast thread-local hit: zero cross-thread lock contention when cloning in parallel test runs.
    let local_hit = LOCAL_SCHEMA_TEMPLATES.with(|cell| {
        let map = cell.borrow();
        map.get(&key).map(|t| {
            let mut db = Sqlite::clone_from(&t.db.c);
            if t.can_dirty_reset {
                db.enable_dirty_tracking();
            }
            (db, t.has_sqlite_sequence)
        })
    });
    if let Some((db, has_seq)) = local_hit {
        return (db, key, has_seq);
    }

    // Slow path (once per worker thread per schema): copy from shared process template or build once.
    let (local_copy, can_dirty_reset, has_seq) = {
        let cache = sqlite_schema_templates().lock().unwrap_or_else(|p| p.into_inner());
        if let Some(src) = cache.get(&key) {
            (Sqlite::clone_from(&src.db.c), src.can_dirty_reset, src.has_sqlite_sequence)
        } else {
            drop(cache);
            let mut built = Sqlite::memory();
            built.batch(&crate::sysschema::system_schema(Dialect::Sqlite)).expect("system schema");
            built.batch(schema).expect("schema.sql");
            let has_triggers_or_vtab = built
                .query("SELECT 1 FROM sqlite_master WHERE type = 'trigger' OR sql LIKE 'CREATE VIRTUAL TABLE%' LIMIT 1", &[])
                .map(|r| !r.is_empty())
                .unwrap_or(true);
            let has_without_rowid = schema.to_ascii_lowercase().contains("without rowid");
            let can_dirty_reset = !has_triggers_or_vtab && !has_without_rowid;
            let has_seq = built
                .query("SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'sqlite_sequence' LIMIT 1", &[])
                .map(|r| !r.is_empty())
                .unwrap_or(false);
            let copy = Sqlite::clone_from(&built.c);
            let mut cache = sqlite_schema_templates().lock().unwrap_or_else(|p| p.into_inner());
            if cache.len() < 16 {
                cache.entry(key).or_insert(SqliteTemplate { db: built, can_dirty_reset, has_sqlite_sequence: has_seq });
            }
            (copy, can_dirty_reset, has_seq)
        }
    };

    let mut ret = Sqlite::clone_from(&local_copy.c);
    if can_dirty_reset {
        ret.enable_dirty_tracking();
    }
    LOCAL_SCHEMA_TEMPLATES.with(|cell| {
        let mut map = cell.borrow_mut();
        if map.len() < 8 {
            map.entry(key).or_insert(SqliteTemplate { db: local_copy, can_dirty_reset, has_sqlite_sequence: has_seq });
        }
    });
    (ret, key, has_seq)
}

impl TestDb {
    /// A private SQLite database in memory.
    pub fn new(schema: &str) -> TestDb {
        TestDb::open("sqlite", schema)
    }
    /// A private, empty database of the app's kind (`"sqlite"` or `"postgres"`) with the schema loaded.
    pub fn open(database: &str, schema: &str) -> TestDb {
        let (conn, sync, schema_hash, clean_sqlite, has_sqlite_sequence, can_recycle) = match database {
            "sqlite" => {
                let key = schema_facts(schema).key;
                let reused = IDLE_SQLITE_TEST_DB.with(|cell| {
                    let mut slot = cell.borrow_mut();
                    if slot.as_ref().is_some_and(|r| r.key == key) { slot.take().map(|r| (r.conn, r.has_seq)) } else { None }
                });
                if let Some((conn, has_seq)) = reused {
                    (conn, None, Some(key), true, has_seq, true)
                } else {
                    let (conn, key, has_seq) = sqlite_open_cached(schema);
                    let can_rec = conn.has_dirty_tracking();
                    (Box::new(conn) as Box<dyn Conn>, None, Some(key), true, has_seq, can_rec)
                }
            }
            "postgres" => {
                let (conn, sync) = pg::open(schema);
                (conn, Some(sync), None, false, false, false)
            }
            other => panic!("tests cannot open a `{other}` database"),
        };
        TestDb {
            conn,
            now_ms: TEST_NOW_MS,
            body: Vec::new(),
            meta: RequestMeta::default(),
            cookies: Vec::new(),
            api_key: None,
            auth_refused: None,
            calls: 0,
            sync,
            seeded: false,
            empty: None,
            schema_hash,
            clean_sqlite,
            has_sqlite_sequence,
            can_recycle,
            ddl_tainted: false,
            mark: None,
            at_mark: false,
            plain: database != "sqlite" || !schema_facts(schema).may_mark,
            held: None,
            asked: None,
        }
    }
    /// For a script that may roll its transaction back by itself (`INSERT OR ROLLBACK`): its
    /// databases are never marked, so that its transactions are the database's own.
    pub fn keep_plain(&mut self) {
        self.plain = true;
    }
    /// The clock, the calls and the request back to what they are in a new test.
    fn start_over(&mut self) {
        (self.now_ms, self.calls, self.seeded, self.clean_sqlite, self.meta, self.api_key, self.auth_refused) =
            (TEST_NOW_MS, 0, false, false, RequestMeta::default(), None, None);
        self.held = None;
    }
    /// Delete the rows of every table written to since the database was empty. False when the
    /// connection does not keep track of those, or a row stays.
    fn clear_dirty(&mut self) -> bool {
        let Some(dirty) = self.conn.take_dirty_tables() else { return false };
        if dirty.is_empty() {
            return true;
        }
        let mut sql = String::from("PRAGMA foreign_keys=OFF;");
        for t in &dirty {
            sql.push_str(&format!("DELETE FROM \"{}\";", t.replace('"', "\"\"")));
        }
        if self.has_sqlite_sequence {
            sql.push_str("DELETE FROM \"sqlite_sequence\";");
        }
        sql.push_str("PRAGMA foreign_keys=ON;");
        let ok = self.conn.batch(&sql).is_ok();
        // Clear any dirty marks recorded by the DELETE statements themselves.
        let _ = self.conn.take_dirty_tables();
        ok
    }
    /// The database was restarted with its seed in, and something else than that seed is asked
    /// of it: make it the empty one a restart promises.
    fn settle(&mut self) {
        if !std::mem::take(&mut self.at_mark) {
            return;
        }
        self.mark = None;
        let emptied = self.conn.leave_mark() && (self.clear_dirty() || self.emptying().is_some_and(|sql| self.conn.batch(&sql).is_ok()));
        if !emptied && let Some(key) = self.schema_hash {
            // A database of this schema was opened before, so its template is there.
            let template = sqlite_schema_templates().lock().unwrap_or_else(|p| p.into_inner());
            if let Some(t) = template.get(&key) {
                self.conn = Box::new(Sqlite::clone_from(&t.db.c));
                self.can_recycle = false;
            }
        }
        self.held = None;
    }
    /// Make this the empty database it was when it was opened: the schema and no rows, ids
    /// starting over. `database` and `schema` are what it was opened with.
    ///
    /// On SQLite the rows are deleted in place, which keeps the connection and with it every
    /// statement it has prepared: making the tables again for each of a property test's
    /// sequences cost more than the calls. Emptying in place is the same as starting anew
    /// only when deleting has no effects of its own, so a schema with triggers gets a new
    /// database instead. On PostgreSQL the connection goes back and another (emptied) one is
    /// taken, as between tests.
    pub fn restart(&mut self, database: &str, schema: &str) {
        self.settle();
        if let Some(mark) = &mut self.mark {
            if !self.ddl_tainted && self.conn.back_to_mark() {
                mark.changes = self.conn.changes().unwrap_or(0);
                let held = mark.held.map(|k| (mark.changes, k));
                self.start_over();
                (self.at_mark, self.held) = (true, held);
                return;
            }
            // The mark is gone: only a new database is known to be empty.
            self.mark = None;
            self.empty = Some(None);
        } else if database == "sqlite" && !self.ddl_tainted && self.conn.rollback().is_ok() && self.clear_dirty() {
            self.empty = Some(Some(String::new()));
            self.start_over();
            self.clean_sqlite = !self.plain;
            return;
        }
        if database == "sqlite" && self.empty.is_none() {
            self.empty = Some(self.emptying());
        }
        match self.empty.clone().flatten() {
            Some(sql) if self.conn.rollback().is_ok() && self.conn.batch(&sql).is_ok() => self.start_over(),
            _ => {
                // What was worked out about this schema holds for the new database too.
                let (empty, plain) = (self.empty.take(), self.plain);
                // The connection goes back before another is asked for: a test never holds
                // two. (A test binary makes only so many PostgreSQL schemas. Four property
                // tests of one shard that each held theirs while waiting for a second one
                // waited for each other, for good.)
                self.conn = Box::new(Sqlite::memory());
                *self = TestDb::open(database, schema);
                (self.empty, self.plain) = (empty, plain);
            }
        }
    }
    /// The statements that delete every row of an SQLite database, when deleting is all they do.
    fn emptying(&mut self) -> Option<String> {
        let names = |rows: Vec<Vec<Val>>| -> Vec<String> {
            rows.into_iter().filter_map(|r| if let Some(Val::Text(n)) = r.into_iter().next() { Some(n) } else { None }).collect()
        };
        // A trigger makes deleting do more than delete. A virtual table (a full-text index)
        // keeps its rows in tables of its own that are not rows to delete one by one:
        // emptied that way, the index is broken. Either gets a new database instead.
        if !self.conn.query("SELECT name FROM sqlite_master WHERE type = 'trigger' OR sql LIKE 'CREATE VIRTUAL TABLE%'", &[]).ok()?.is_empty() {
            return None;
        }
        // `sqlite_sequence` holds the counters of AUTOINCREMENT columns: emptied, they start over.
        let tables =
            names(self.conn.query("SELECT name FROM sqlite_master WHERE type = 'table' AND (name NOT LIKE 'sqlite_%' OR name = 'sqlite_sequence')", &[]).ok()?);
        // With foreign keys off the order does not matter and nothing cascades.
        let mut sql = String::from("PRAGMA foreign_keys=OFF;");
        for t in tables {
            sql.push_str(&format!("DELETE FROM \"{}\";", t.replace('"', "\"\"")));
        }
        sql.push_str("PRAGMA foreign_keys=ON;");
        Some(sql)
    }
    /// Replace `:now` and `:today` outside SQL string literals and comments.
    fn expand_now(sql: &str, now_ms: i64) -> std::borrow::Cow<'_, str> {
        crate::time::expand_seed_clock(sql, now_ms)
    }
    /// More rows are about to be loaded by statements of `kind`, on top of what is there.
    fn before_rows(&mut self, kind: SeedKind) {
        self.clean_sqlite = false;
        self.held = None;
        if kind == SeedKind::Rows {
            return;
        }
        // A PRAGMA or a transaction of the seed's own means something else inside a mark, and
        // a setting it changes must not reach the next test.
        self.can_recycle = false;
        if self.mark.take().is_some() {
            self.conn.leave_mark();
        }
        if kind == SeedKind::Ddl {
            self.ddl_tainted = true;
            self.empty = Some(None);
            self.conn.taint_schema();
        }
    }
    pub fn seed(&mut self, sql: &str) {
        self.settle();
        let expanded = Self::expand_now(sql, self.now_ms);
        self.before_rows(seed_kind(&expanded));
        if let Err(e) = self.conn.batch(&expanded) {
            panic!("seed failed: {e}\n{expanded}");
        }
        self.seeded = self.sync.is_some();
    }
    /// Load rows from a place with a name: the app's seed file, a fixture, an example's seed.
    /// A failure names that place and not the SQL, which the reader can open there.
    ///
    /// On SQLite a seed that comes again (the app's, in every sequence of every property test;
    /// a fixture many examples name) is loaded into a database once per thread. The database is
    /// marked with the rows in, and is brought back to the mark each time they are asked for:
    /// loading them again took most of the time tests took.
    pub fn seed_from(&mut self, what: &str, sql: &str) {
        let clock = seed_clock(sql, self.now_ms);
        if self.at_mark && self.mark.as_ref().is_some_and(|m| m.clock == clock && m.seed == sql) {
            self.at_mark = false;
            return;
        }
        self.settle();
        let first = self.clean_sqlite && !self.plain;
        if first
            && let Some(key) = self.schema_hash
            && let Some(m) = take_marked(&key, sql, clock)
        {
            let empty = std::mem::replace(&mut self.conn, m.conn);
            if self.can_recycle {
                park_empty(RecycledSqlite { key, conn: empty, has_seq: m.has_seq });
            }
            self.held = m.mark.held.map(|k| (m.mark.changes, k));
            (self.mark, self.clean_sqlite) = (Some(m.mark), false);
            return;
        }
        let expanded = Self::expand_now(sql, self.now_ms);
        let given = sql;
        let sql: &str = &expanded;
        let kind = seed_kind(sql);
        let has_ddl = kind == SeedKind::Ddl;
        self.before_rows(kind);
        if first && !has_ddl {
            if let Err(e) = self.conn.batch(sql) {
                panic!(
                    "{what} does not load into the schema: {e}\n  fix: correct the rows there so that they fit schema.sql (`kumi check` loads the seed file and names the statement)"
                );
            }
            if kind == SeedKind::Rows && self.schema_hash.is_some_and(|key| seen_before(&key, given, clock)) && self.conn.mark() {
                self.mark = Some(Mark { seed: given.to_string(), clock, held: None, changes: self.conn.changes().unwrap_or(0) });
            }
            self.seeded = false;
            return;
        }
        self.clean_sqlite = false;
        // On PostgreSQL the sequences are moved past the ids these rows were given in the same
        // round trip, not in one of their own before the next call. When the seed itself ran DDL
        // (e.g. `DROP TABLE`), run the seed first and sync sequences best-effort so a dropped
        // table's sequence does not fail the seed load.
        let loaded = if has_ddl {
            let res = self.conn.batch(sql);
            if res.is_ok()
                && let Some(sync) = &self.sync
            {
                let _ = self.conn.batch(sync);
            }
            res
        } else {
            match &self.sync {
                Some(sync) => self.conn.batch(&format!("{sql}\n;\n{sync}")),
                None => self.conn.batch(sql),
            }
        };
        if let Err(e) = loaded {
            panic!(
                "{what} does not load into the schema: {e}\n  fix: correct the rows there so that they fit schema.sql (`kumi check` loads the seed file and names the statement)"
            );
        }
        self.seeded = false;
    }
    /// Collect what calls on this database push to live pages, for `pushed`. `watch` is the
    /// app's: every table a live page watches, with the columns pages key on. The tracking
    /// is the database's own, the one a server uses: the change hook on SQLite, the notify
    /// triggers on PostgreSQL.
    pub fn watch(&mut self, watch: &[(&str, &[&str])]) {
        self.settle();
        self.clean_sqlite = false;
        self.can_recycle = false;
        if let Err(e) = self.conn.track(watch) {
            panic!("the test database cannot track what live pages watch: {e}");
        }
    }
    /// The topics of everything committed since the last call of this: `table`, and
    /// `table.column=value` for the old and the new value of every watched column.
    pub fn pushed(&mut self) -> Vec<String> {
        let mut topics = self.conn.take_topics();
        topics.sort();
        topics
    }
    /// Count calls from `n` on, so that the calls of two databases do not get the same seeds.
    pub fn calls_from(&mut self, n: u64) {
        self.calls = n;
    }
    /// The environment for the next call. Each call gets its own deterministic seed.
    pub fn env(&mut self) -> Env<'_> {
        self.settle();
        self.clean_sqlite = false;
        if let (true, Some(sync)) = (self.seeded, &self.sync) {
            // A seed gives its rows ids of its own; the next id the script is handed must be free.
            if self.ddl_tainted {
                let _ = self.conn.query(sync, &[]);
            } else {
                self.conn.query(sync, &[]).expect("moving the sequences past the seeded ids");
            }
            self.seeded = false;
        }
        self.calls += 1;
        Env {
            conn: &mut *self.conn,
            now_ms: self.now_ms,
            seed: self.calls,
            job: None,
            body: &self.body,
            meta: Some(&self.meta),
            cookies: &self.cookies,
            api_key: self.api_key.clone(),
            auth_refused: self.auth_refused,
        }
    }
    /// The first column of the first row, as an integer.
    pub fn int(&mut self, sql: &str) -> i64 {
        self.settle();
        match self.conn.query(sql, &[]) {
            Ok(rows) => match rows.first().and_then(|r| r.first()) {
                Some(Val::Int(n)) => *n,
                other => panic!("expected one integer from `{sql}`, got {other:?}"),
            },
            Err(e) => panic!("`{sql}` failed: {e}"),
        }
    }
    /// The first column of the first row, as text (integers are printed).
    pub fn text(&mut self, sql: &str) -> String {
        self.settle();
        match self.conn.query(sql, &[]) {
            Ok(rows) => match rows.first().and_then(|r| r.first()) {
                Some(Val::Text(s)) => s.clone(),
                Some(Val::Int(n)) => n.to_string(),
                Some(Val::Float(f)) => f.to_string(),
                Some(Val::Null) => "null".to_string(),
                None => panic!("`{sql}` returned no rows"),
            },
            Err(e) => panic!("`{sql}` failed: {e}"),
        }
    }
    /// The first column of the first row, as a finite float.
    pub fn float(&mut self, sql: &str) -> f64 {
        self.settle();
        match self.conn.query(sql, &[]) {
            Ok(rows) => match rows.first().and_then(|r| r.first()) {
                Some(Val::Float(f)) if f.is_finite() => *f,
                Some(Val::Int(n)) => *n as f64,
                Some(Val::Text(s)) => {
                    s.trim().parse::<f64>().ok().filter(|f| f.is_finite()).unwrap_or_else(|| panic!("expected one float from `{sql}`, got Text({s:?})"))
                }
                other => panic!("expected one float from `{sql}`, got {other:?}"),
            },
            Err(e) => panic!("`{sql}` failed: {e}"),
        }
    }
    /// Each invariant is `(name, sql, expected)`: the query must return exactly `expected`.
    /// The first one that does not: its name, its SQL, and both numbers.
    ///
    /// They are not asked again while the database has written no row since they last all held:
    /// most calls of a property test are refused, and leave nothing to look at.
    pub fn broken(&mut self, invariants: &[(&str, &str, i64)]) -> Option<String> {
        self.settle();
        let place = (invariants.as_ptr() as usize, invariants.len());
        let key = match self.asked {
            Some((at, key)) if at == place => key,
            _ => {
                let key = invariants_key(invariants);
                self.asked = Some((place, key));
                key
            }
        };
        let now = self.conn.changes().zip(key);
        if now.is_some() && self.held == now {
            return None;
        }
        for (name, sql, want) in invariants {
            let got = self.int(sql);
            if got != *want {
                let rows = if *want == 0 { self.counted(sql).unwrap_or_default() } else { String::new() };
                return Some(format!("{name}\n  {sql}\n  expected {want}, got {got}{rows}"));
            }
        }
        self.held = now;
        if let (Some(mark), Some((changes, key))) = (&mut self.mark, now)
            && mark.changes == changes
        {
            mark.held = Some(key);
        }
        None
    }
    /// Fail when an invariant does not hold. `at` says where: the spec file and the example.
    pub fn check(&mut self, invariants: &[(&str, &str, i64)], at: &str) {
        if let Some(b) = self.broken(invariants) {
            panic!("{at}: invariant broken: {b}");
        }
    }
    /// An example's rows (its fixtures and its seed) are loaded and the script has not been
    /// called: fail when they break an invariant themselves, and say that it was they.
    pub fn check_seeded(&mut self, invariants: &[(&str, &str, i64)], at: &str) {
        if let Some(b) = self.broken(invariants) {
            panic!(
                "{at}: the example's seed breaks an invariant before the script runs: {b}\n  fix: the script has not been called yet. Correct the rows of the example's `seed` (and of its fixtures) so that they hold the invariant themselves: every invariant of the app is checked on the rows an example starts from"
            );
        }
    }
    /// For an invariant that counts rows which should not exist (`SELECT COUNT(*) FROM ...`
    /// expected to be 0): the first of the rows it counts, each as its values in column order.
    fn counted(&mut self, sql: &str) -> Option<String> {
        const SHOWN: usize = 3;
        let flat = sql.trim().trim_end_matches(';').trim_end();
        let upper = flat.to_ascii_uppercase();
        let rest = upper.strip_prefix("SELECT")?.trim_start().strip_prefix("COUNT(*)")?.trim_start();
        if !rest.starts_with("FROM") || upper.contains(" LIMIT ") || upper.contains(" GROUP BY ") {
            return None;
        }
        let from = &flat[flat.len() - rest.len()..];
        let rows = self.conn.query(&format!("SELECT * {from} LIMIT {}", SHOWN + 1), &[]).ok()?;
        if rows.is_empty() {
            return None;
        }
        // The column names, where the rows are those of one table (with an optional alias).
        let mut words = from[4..].split_whitespace();
        let table = words.next().unwrap_or("").trim_matches('"').to_string();
        let next = words.next();
        let one_table = !upper.contains(" JOIN ")
            && !table.contains(',')
            && match next {
                None => true,
                Some(w) if w.eq_ignore_ascii_case("WHERE") => true,
                Some(w) if w.eq_ignore_ascii_case("AS") => words.next().is_some() && words.next().is_none_or(|x| x.eq_ignore_ascii_case("WHERE")),
                Some(_) => words.next().is_none_or(|x| x.eq_ignore_ascii_case("WHERE")),
            };
        let mut names: Vec<String> = Vec::new();
        if one_table && !table.is_empty() && table.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
            // `sync` is set on PostgreSQL only.
            let ask = match self.sync {
                None => format!("SELECT name FROM pragma_table_info('{table}') ORDER BY cid"),
                Some(_) => format!(
                    "SELECT column_name::text FROM information_schema.columns WHERE table_schema = current_schema() AND table_name = '{table}' ORDER BY ordinal_position"
                ),
            };
            let found = self.conn.query(&ask, &[]);
            names = found.unwrap_or_default().into_iter().filter_map(|r| if let Some(Val::Text(n)) = r.into_iter().next() { Some(n) } else { None }).collect();
        }
        let named = names.len() == rows[0].len();
        let mut s = String::from(if named { "\n  the rows it counts:" } else { "\n  the rows it counts (values in column order):" });
        for r in rows.iter().take(SHOWN) {
            let vals: Vec<String> = r
                .iter()
                .enumerate()
                .map(|(i, v)| {
                    let v = match v {
                        Val::Int(n) => n.to_string(),
                        Val::Float(f) => f.to_string(),
                        Val::Text(t) if t.chars().count() > 40 => format!("'{}...'", t.chars().take(40).collect::<String>()),
                        Val::Text(t) => format!("'{t}'"),
                        Val::Null => "NULL".to_string(),
                    };
                    if named { format!("{} = {v}", names[i]) } else { v }
                })
                .collect();
            s.push_str(&format!("\n    {}", vals.join(", ")));
        }
        if rows.len() > SHOWN {
            s.push_str("\n    ...");
        }
        Some(s)
    }
}

/// True when two finite floats are equal within floating-point rounding tolerance.
pub fn float_eq(a: f64, b: f64) -> bool {
    a.is_finite() && b.is_finite() && (a - b).abs() <= 1e-9 * a.abs().max(b.abs()).max(1.0)
}

/// True when two JSON strings represent the same JSON value (ignoring whitespace/key order? exact parse equality).
pub fn json_eq(a: &str, b: &str) -> bool {
    match (crate::json::parse(a), crate::json::parse(b)) {
        (Ok(x), Ok(y)) => x == y,
        _ => false,
    }
}

/// How many sequences of calls a property test makes. Each starts from a database that holds
/// the seed file's rows and nothing else, so what a call does to an untouched seed row is seen
/// in every one of them, not only in the first.
pub const SEQUENCES: usize = 24;

/// How many calls sequence `seq` makes: mostly two, every sixth one six, 64 in all. The short
/// ones are the many fresh starts; the long ones let calls build on each other's rows.
pub fn sequence_len(seq: usize) -> usize {
    if seq % 6 == 5 { 6 } else { 2 }
}

/// The inputs of one sequence of a property test. They depend on the script and on the number
/// of the sequence and on nothing else, so a failure shows again on the next run.
///
/// The first call of a sequence is not drawn at random. It names a row of the seed: every
/// `int` input that allows it gets the same seeded id, and the sequences walk through those
/// ids in turn. For each id they also walk through the roles that may call the script and the
/// values of its `one_of` and `bool` inputs, like the digits of a counter. So every pairing of
/// a seeded id with a role and with each such value is tried on untouched data, as far as
/// `SEQUENCES` reaches. Later calls are random, and still name seeded ids about half the time.
pub struct Gen {
    rng: Rng,
    ids: &'static [i64],
    /// In the first call: the seeded id it names, and the counter's remaining digits.
    focus: Option<i64>,
    walk: Option<u64>,
}

impl Gen {
    /// `ids`: ids that exist in the seed, in ascending order.
    pub fn new(script: u64, seq: usize, ids: &'static [i64]) -> Gen {
        let rng = Rng::new(script ^ (seq as u64 + 1).wrapping_mul(0xA24B_AED4_963E_E407));
        let mut walk = seq as u64;
        let focus = (!ids.is_empty()).then(|| {
            let id = ids[(walk % ids.len() as u64) as usize];
            walk /= ids.len() as u64;
            id
        });
        Gen { rng, ids, focus, walk: Some(walk) }
    }
    /// The inputs of the next call are about to be drawn; `n` counts the sequence's calls from 0.
    pub fn call(&mut self, n: usize) {
        if n > 0 {
            (self.focus, self.walk) = (None, None);
        }
    }
    fn digit(&mut self, radix: usize) -> Option<usize> {
        let w = self.walk.as_mut()?;
        let d = (*w % radix as u64) as usize;
        *w /= radix as u64;
        Some(d)
    }
    /// An integer in `min..=max`: the edges, ids the seed holds, small numbers (the ids of rows
    /// the sequence itself added), anything.
    pub fn int(&mut self, min: i64, max: i64) -> i64 {
        if let Some(id) = self.focus.filter(|id| (min..=max).contains(id)) {
            return id;
        }
        let seeded: Vec<i64> = self.ids.iter().copied().filter(|id| (min..=max).contains(id)).collect();
        match self.rng.range(0, 9) {
            0 => min,
            1 => max,
            2..=5 if !seeded.is_empty() => seeded[self.rng.range(0, seeded.len() as i64 - 1) as usize],
            2..=6 => {
                let top = self.ids.last().map_or(6, |last| last.saturating_add(3).max(6));
                self.rng.range(min.max(0).min(max), max.min(top).max(min))
            }
            _ => self.rng.range(min, max),
        }
    }
    pub fn text(&mut self, min: i64, max: i64) -> String {
        gen_text(&mut self.rng, min, max)
    }
    /// One of a fixed list: the values of a `one_of` input, the roles that may call a script.
    pub fn pick<'a>(&mut self, of: &[&'a str]) -> &'a str {
        match self.digit(of.len().max(1)) {
            Some(d) => of[d],
            None => pick(&mut self.rng, of),
        }
    }
    pub fn flag(&mut self) -> bool {
        match self.digit(2) {
            Some(d) => d == 1,
            None => self.rng.range(0, 1) == 1,
        }
    }
    /// A canonical lowercase v4-shaped UUID.
    pub fn uuid(&mut self) -> String {
        let mut b = [0u8; 16];
        let lo = self.rng.range(i64::MIN, i64::MAX) as u64;
        let hi = self.rng.range(i64::MIN, i64::MAX) as u64;
        b[..8].copy_from_slice(&lo.to_le_bytes());
        b[8..].copy_from_slice(&hi.to_le_bytes());
        b[6] = (b[6] & 0x0f) | 0x40;
        b[8] = (b[8] & 0x3f) | 0x80;
        format!(
            "{:02x}{:02x}{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
            b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7], b[8], b[9], b[10], b[11], b[12], b[13], b[14], b[15]
        )
    }
    /// A small valid JSON object (`{"k":1}`).
    pub fn json(&mut self) -> String {
        let n = self.rng.range(-100, 100);
        format!("{{\"k\":{n}}}")
    }
    /// A finite float within `min..=max`.
    pub fn float(&mut self, min: f64, max: f64) -> f64 {
        let (lo, hi) = if min <= max { (min, max) } else { (max, min) };
        match self.rng.range(0, 9) {
            0 => lo,
            1 => hi,
            _ => {
                let t = (self.rng.range(0, 10_000) as f64) / 10_000.0;
                let span = hi - lo;
                let v = if span.is_finite() { lo + span * t } else { lo * (1.0 - t) + hi * t };
                if v.is_finite() { v.clamp(lo, hi) } else { lo }
            }
        }
    }
    /// A nested value for `shape`: numbers and texts as `int` and `text` draw them, an
    /// optional field given two times in three, a list from its fewest items to a few more.
    ///
    /// One value in twelve is beyond a bound instead: a number one past its `min` or `max`,
    /// a text one character too long or too short, a word that is not one of the list's, a
    /// list with one item too many or too few. A script must refuse it as `invalid`.
    pub fn nested(&mut self, shape: &crate::nested::Shape) -> crate::nested::Val {
        let mut beyond = self.rng.range(0, 11) == 0;
        self.nested_in(shape, &mut beyond)
    }
    /// `beyond`: a bound is still to be broken, at the first place the dice pick.
    fn nested_in(&mut self, shape: &crate::nested::Shape, beyond: &mut bool) -> crate::nested::Val {
        use crate::nested::{Shape, Val};
        match shape {
            Shape::Int { min, max } => {
                if self.breaks(beyond, min.is_some_and(|n| n > i64::MIN) || max.is_some_and(|n| n < i64::MAX)) {
                    return Val::Int(match (min, max) {
                        (Some(lo), _) if *lo > i64::MIN && (max.is_none() || self.rng.range(0, 1) == 0) => lo - 1,
                        (_, Some(hi)) if *hi < i64::MAX => hi + 1,
                        (Some(lo), _) => lo.saturating_sub(1),
                        _ => 0,
                    });
                }
                Val::Int(self.int(min.unwrap_or(i64::MIN), max.unwrap_or(i64::MAX)))
            }
            Shape::Text { one_of, .. } if !one_of.is_empty() => {
                if self.breaks(beyond, true) {
                    return Val::Text(format!("{} and not one of them", one_of[0]));
                }
                let of: Vec<&str> = one_of.iter().map(String::as_str).collect();
                Val::Text(self.pick(&of).to_string())
            }
            Shape::Text { min, max, .. } => {
                if self.breaks(beyond, max.is_some() || min.is_some_and(|n| n > 0)) {
                    return Val::Text(match (min, max) {
                        (_, Some(hi)) => "a".repeat((*hi).clamp(0, 100_000) as usize + 1),
                        (Some(lo), None) => "a".repeat((*lo - 1).max(0) as usize),
                        (None, None) => String::new(),
                    });
                }
                Val::Text(self.text(min.unwrap_or(1).max(1), max.unwrap_or(40)).trim().to_string()).or_text(min.unwrap_or(1).max(1))
            }
            Shape::Float { min, max } => {
                if self.breaks(beyond, min.is_some() || max.is_some()) {
                    return Val::Float(match (min, max) {
                        (Some(lo), _) if max.is_none() || self.rng.range(0, 1) == 0 => lo - 1.0,
                        (_, Some(hi)) => hi + 1.0,
                        _ => 0.0,
                    });
                }
                let lo = min.unwrap_or(-1000.0);
                let hi = max.unwrap_or(1000.0);
                Val::Float(self.float(lo, hi))
            }
            Shape::Bool => Val::Bool(self.flag()),
            Shape::Date => Val::Date(crate::time::Date::from_ms(self.int(0, 4_102_444_800_000))),
            Shape::DateTime => Val::DateTime(crate::time::DateTime::from_ms(self.int(0, 4_102_444_800_000))),
            Shape::Uuid => Val::Uuid(self.uuid()),
            Shape::Json => Val::Json(self.json()),
            Shape::Obj(members) => Val::Obj(
                members
                    .iter()
                    .map(|m| {
                        let v = if m.optional && !self.given() { Val::Null } else { self.nested_in(&m.shape, beyond) };
                        (m.name.clone(), v)
                    })
                    .collect(),
            ),
            Shape::List { item, min_items, max_items } => {
                let lo = (*min_items).max(0);
                let n = if self.breaks(beyond, *max_items < 10_000 || lo > 0) {
                    if *max_items < 10_000 { max_items + 1 } else { lo - 1 }
                } else {
                    self.range(lo, (*max_items).min(lo + 3))
                };
                Val::List((0..n).map(|_| self.nested_in(item, beyond)).collect())
            }
        }
    }
    /// Whether this place is where a nested value's bound is broken: one is still to be
    /// broken, this place has one, and the dice say here.
    fn breaks(&mut self, beyond: &mut bool, has_bound: bool) -> bool {
        if *beyond && has_bound && self.rng.range(0, 1) == 0 {
            *beyond = false;
            return true;
        }
        false
    }
    /// A file within a field's rule: of one of the content types it takes (any when it
    /// takes all), from empty to `max_bytes` long and never more than two kilobytes. Its
    /// bytes say what it is where its type has a signature, as an honest sender's do.
    pub fn file(&mut self, max_bytes: i64, accept: &[&str]) -> crate::files::File {
        let kind = if accept.is_empty() { "application/octet-stream" } else { accept[self.rng.range(0, accept.len() as i64 - 1) as usize] };
        let (signature, ext): (&[u8], &str) = match kind {
            "image/png" => (b"\x89PNG\r\n\x1a\n", "png"),
            "image/jpeg" => (b"\xff\xd8\xff\xe0", "jpg"),
            "image/gif" => (b"GIF89a", "gif"),
            "image/webp" => (b"RIFF\x24\0\0\0WEBPVP8 ", "webp"),
            "application/pdf" => (b"%PDF-1.7\n", "pdf"),
            "text/csv" => (b"", "csv"),
            "text/plain" => (b"", "txt"),
            _ => (b"", "bin"),
        };
        let most = max_bytes.clamp(0, 2048);
        let len = match self.rng.range(0, 5) {
            0 => signature.len() as i64,
            1 => most,
            _ => self.rng.range(0, most),
        }
        .max(signature.len() as i64)
        .min(max_bytes.max(0)) as usize;
        let mut bytes = signature[..signature.len().min(len)].to_vec();
        let text = kind.starts_with("text/");
        while bytes.len() < len {
            bytes.push(if text { b"abc,xyz 019\n"[self.rng.range(0, 11) as usize] } else { self.rng.range(0, 255) as u8 });
        }
        let name = format!("{}.{ext}", gen_text(&mut self.rng, 1, 12));
        crate::files::File::test(&name, kind, &bytes)
    }
    /// Whether an optional input is given: two times in three.
    pub fn given(&mut self) -> bool {
        self.rng.range(0, 2) != 0
    }
    /// A value in `lo..=hi`, at random.
    pub fn range(&mut self, lo: i64, hi: i64) -> i64 {
        self.rng.range(lo, hi)
    }
}

/// What a sequence of a property test has done so far, for a failure to print: which
/// sequence, which call, and every input since the seed was loaded. That is all it takes to
/// see the failure again, by hand or as an example.
pub struct Trace {
    file: &'static str,
    seed_file: &'static str,
    seq: usize,
    calls: Vec<String>,
    told: bool,
}

impl Trace {
    pub fn new(file: &'static str, seed_file: &'static str, seq: usize) -> Trace {
        Trace { file, seed_file, seq, calls: Vec::new(), told: false }
    }
    /// A call is about to be made with this input, by this caller.
    pub fn call(&mut self, shown: String) {
        self.calls.push(shown);
    }
    fn text(&self, what: &str) -> String {
        let from = match self.seed_file {
            "" => "an empty database (the app has no seed file)".to_string(),
            f => format!("a database holding the rows of {f}"),
        };
        let mut s = format!(
            "{}, property test, sequence {} of {SEQUENCES}, call {}: {what}\n  the calls of this sequence, in order, starting from {from}:",
            self.file,
            self.seq + 1,
            self.calls.len()
        );
        for (i, c) in self.calls.iter().enumerate() {
            s.push_str(&format!("\n    {}. {c}", i + 1));
        }
        s.push_str("\n  The test makes the same calls on every run. Fix the script or tighten [input]; an [[example]] with the last call keeps the case.");
        s
    }
    /// The failure message: what went wrong, where, and the calls that led to it.
    pub fn fail(&mut self, what: &str) -> String {
        self.told = true;
        self.text(what)
    }
    /// The last call left an invariant broken; `which` is what `TestDb::broken` returned.
    pub fn broken(&mut self, which: &str) -> String {
        self.fail(&format!("invariant broken: {which}"))
    }
    /// The last call ended in a database error, which a script is expected to prevent.
    pub fn db_error(&mut self, e: &crate::db::DbError) -> String {
        self.fail(&format!(
            "the script hit a database error it should have prevented: {e}\n  If this is a FOREIGN KEY failure, the script inserted a row pointing at a row that does not exist. The generated actor ids are 1 to 4 and need not exist in your users table: look the row up first and return a declared error."
        ))
    }
}

impl Drop for Trace {
    /// A script that panics takes the test down from inside the call: say which call it was.
    fn drop(&mut self) {
        if std::thread::panicking() && !self.told && !self.calls.is_empty() {
            eprintln!("{}", self.text("the script panicked (the message is above)"));
        }
    }
}

/// The longest text a property test makes for a field whose `max` is larger than this (unless
/// its `min` is larger still). A rule such as `max = 100000000` says what a caller may send; a
/// test that built huge texts for every edge case would waste time and memory without finding
/// different bugs than a multi-kilobyte string (still large enough to span SQLite pages).
pub const LONGEST_TEXT: i64 = 4_096;

/// Text of `min..=max` characters, including quotes, markup and non-ASCII. The longest is `max`,
/// or `LONGEST_TEXT` characters where `max` is beyond that.
pub fn gen_text(rng: &mut Rng, min: i64, max: i64) -> String {
    const POOL: &[&str] = &["a", "b", "Z", "0", " ", "'", "\"", "<", "&", "é", "ø", "日", "-", "@", "."];
    let len = match rng.range(0, 5) {
        0 => min,
        1 => max.min(LONGEST_TEXT.max(min)),
        _ => rng.range(min, max.min(min + 24)),
    };
    let len = len.max(0) as usize;
    if len <= 64 {
        let mut out = String::with_capacity(len * 2);
        for _ in 0..len {
            out.push_str(POOL[rng.range(0, POOL.len() as i64 - 1) as usize]);
        }
        return out;
    }
    let mut chunk = String::with_capacity(128);
    for _ in 0..64 {
        chunk.push_str(POOL[rng.range(0, POOL.len() as i64 - 1) as usize]);
    }
    let full = len / 64;
    let rem = len % 64;
    let mut out = String::with_capacity(chunk.len() * (full + 1));
    for _ in 0..full {
        out.push_str(&chunk);
    }
    for _ in 0..rem {
        out.push_str(POOL[rng.range(0, POOL.len() as i64 - 1) as usize]);
    }
    out
}

pub fn pick<'a>(rng: &mut Rng, of: &[&'a str]) -> &'a str {
    of[rng.range(0, of.len() as i64 - 1) as usize]
}

/// Compare a value the script produced with what an example expects, returning a failure line on mismatch.
pub fn ex_same_err<T: PartialEq + std::fmt::Debug>(what: &str, got: T, want: T) -> Option<String> {
    if got != want { Some(format!("{what}: the script gave {got:?}, the example expects {want:?}")) } else { None }
}

/// Compare a value the script produced with what an example expects, and say where.
#[track_caller]
pub fn ex_same<T: PartialEq + std::fmt::Debug>(at: &str, what: &str, got: T, want: T) {
    if let Some(msg) = ex_same_err(what, got, want) {
        panic!("{at}: {msg}");
    }
}

/// Compare a nested value or query row(s) against what an example writes of it, both as JSON.
/// Returns a failure line on mismatch.
pub fn ex_json_err(what: &str, got: &str, want: &str) -> Option<String> {
    use crate::json::Json;
    fn differs(got: &Json, want: &Json, path: &str) -> Option<String> {
        match (got, want) {
            (Json::Null, Json::Obj(_)) => Some(format!("{path}: the script gave null, the example expects {}", want.to_text())),
            (_, Json::Obj(fields)) => fields.iter().find_map(|(k, w)| match got.get(k) {
                Some(g) => differs(g, w, &format!("{path}.{k}")),
                None => Some(format!("{path}.{k}: the script gave nothing, the example expects {}", w.to_text())),
            }),
            (Json::Arr(g), Json::Int(n)) => (g.len() as i64 != *n).then(|| format!("{path}: the script gave {} items, the example expects {n}", g.len())),
            (Json::Arr(g), Json::Arr(w)) if g.len() != w.len() => Some(format!("{path}: the script gave {} items, the example expects {}", g.len(), w.len())),
            (Json::Arr(g), Json::Arr(w)) => g.iter().zip(w).enumerate().find_map(|(i, (g, w))| differs(g, w, &format!("{path}[{i}]"))),
            _ if got.to_text() == want.to_text() => None,
            _ => Some(format!("{path}: the script gave {}, the example expects {}", got.to_text(), want.to_text())),
        }
    }
    match (crate::json::parse(got), crate::json::parse(want)) {
        (Ok(g), Ok(w)) => differs(&g, &w, "").map(|why| format!("{what}{why}")),
        _ => Some(format!("{what}: the script gave {got}, the example expects {want}")),
    }
}

/// Compare a nested value the script produced with what an example writes of it, both as
/// JSON. The example need not write everything: each field it names must be there and
/// equal, and a list is compared item by item (so it must be as long).
#[track_caller]
pub fn ex_json(at: &str, what: &str, got: &str, want: &str) {
    if let Some(msg) = ex_json_err(what, got, want) {
        panic!("{at}: {msg}");
    }
}

/// Fail an example with its location.
#[track_caller]
/// An example's `pushes` entry. `page` is the live page as the example names it, `watched`
/// the topics that page watches for that input and caller, `pushed` what the call committed.
/// `want` says whether the page must be pushed or must be left alone.
pub fn ex_pushes(at: &str, page: &str, watched: &[&str], pushed: &[String], want: bool) {
    let both: Vec<&&str> = watched.iter().filter(|t| pushed.iter().any(|p| p == *t)).collect();
    if both.is_empty() == want {
        let did =
            if pushed.is_empty() { "the call committed no change to anything a live page watches".to_string() } else { format!("the call changed {pushed:?}") };
        ex_fail(
            at,
            if want {
                format!(
                    "the example expects the call to push the live page {page}, and it does not: that page watches {watched:?}; {did}\n  fix: the page's `watch` line must name a table and key the call changes, or the example names the wrong page or input"
                )
            } else {
                format!(
                    "the example expects the call to leave the live page {page} alone, but it pushes it: the page watches {both:?}, which the call changed (all it changed: {pushed:?})"
                )
            },
        );
    }
}

pub fn ex_fail(at: &str, msg: String) -> ! {
    panic!("{at}: {msg}");
}

/// Compact preview of rendered HTML for `html_contains` / `html_lacks` failure messages so a
/// 50 KB page does not flood test output. Short pages (<= 1,600 bytes) are returned verbatim;
/// longer pages show context around `needle` (for `html_lacks`) or the head + tail.
pub fn html_preview(html: &str, needle: Option<&str>) -> String {
    const LIMIT: usize = 1_600;
    if html.len() <= LIMIT {
        return html.to_string();
    }
    let floor = |mut idx: usize| {
        idx = idx.min(html.len());
        while idx > 0 && !html.is_char_boundary(idx) {
            idx -= 1;
        }
        idx
    };
    let ceil = |mut idx: usize| {
        idx = idx.min(html.len());
        while idx < html.len() && !html.is_char_boundary(idx) {
            idx += 1;
        }
        idx
    };
    if let Some(n) = needle
        && let Some(pos) = html.find(n)
    {
        let start = floor(pos.saturating_sub(400));
        let end = ceil((pos + n.len() + 400).min(html.len()));
        let mut out = String::new();
        if start > 0 {
            out.push_str(&format!("... ({start} bytes omitted before match) ...\n"));
        }
        out.push_str(&html[start..end]);
        if end < html.len() {
            out.push_str(&format!("\n... ({} bytes omitted after match; {} bytes total) ...", html.len() - end, html.len()));
        }
        return out;
    }
    let head_end = floor(1_100);
    let tail_start = ceil(html.len().saturating_sub(400));
    format!("{}\n... ({} bytes total; truncated) ...\n{}", &html[..head_end], html.len(), &html[tail_start..])
}

/// Everything an example's `html_contains` and `html_lacks` find wrong with a page, in one
/// message, so that one run is enough to mend them all; `None` when the page is as expected.
/// Both engines say it with this function. `page` is what the message calls the page.
///
/// A text the page holds in another form (other capitals or white space, escaped, with markup
/// in between) is answered with the page's own form of it, and the page is not printed: there
/// is nothing more to see. For any other the page follows once, after what comes closest.
pub fn html_misses(page: &str, html: &str, contains: &[&str], lacks: &[&str]) -> Option<String> {
    let mut lines: Vec<String> = Vec::new();
    // What of the page to show after the last text it does not hold in any form.
    let mut show: Option<Option<String>> = None;
    for needle in contains.iter().filter(|n| !html.contains(**n)) {
        if let Some(has) = other_form(html, needle) {
            lines.push(format!("{page} does not contain {needle:?}, but it has {has:?}"));
            continue;
        }
        let close = closest(html, needle);
        let said = match close.is_empty() {
            true => String::new(),
            false => format!(" (closest: {})", close.iter().map(|c| format!("{c:?}")).collect::<Vec<_>>().join(", ")),
        };
        lines.push(format!("{page} does not contain {needle:?}{said}"));
        show = Some(close.into_iter().next().or(show.flatten()));
    }
    // The page goes last, below every line that is about it.
    let held: Vec<&&str> = lacks.iter().filter(|n| html.contains(**n)).collect();
    lines.extend(held.iter().map(|n| format!("{page} contains {n:?}, which the example says it must not")));
    if lines.is_empty() {
        return None;
    }
    let mut out = lines.join("\n");
    let around = show.clone().flatten().or(held.first().map(|n| n.to_string()));
    if show.is_some() || !held.is_empty() {
        out.push_str(&format!(":\n{}", html_preview(html, around.as_deref())));
    }
    Some(out)
}

/// The page's own form of `needle`: the same characters but for capitals, white space, escaping
/// and markup in between.
fn other_form(html: &str, needle: &str) -> Option<String> {
    let mut escaped = String::new();
    crate::fmt::esc(&mut escaped, needle);
    if escaped != needle && html.contains(&escaped) {
        return Some(escaped);
    }
    // Text without a tag of its own is looked for in the page's text, tags left out.
    let markup = needle.contains('<');
    let plain = |s: &str, tags: bool| -> (String, Vec<usize>) {
        let (mut text, mut at, mut inside) = (String::new(), Vec::new(), false);
        for (i, c) in s.char_indices() {
            match c {
                '<' if tags => inside = true,
                '>' if inside => inside = false,
                _ if inside || c.is_whitespace() => {}
                _ => {
                    for l in c.to_lowercase() {
                        text.push(l);
                        at.resize(text.len(), i);
                    }
                }
            }
        }
        (text, at)
    };
    let (text, at) = plain(html, !markup);
    for want in [needle, escaped.as_str()] {
        let (want, _) = plain(want, false);
        // A short text is found across any two cells of a table.
        if want.chars().count() < 4 {
            continue;
        }
        if let Some(from) = text.find(&want) {
            let (start, last) = (at[from], at[from + want.len() - 1]);
            let end = last + html[last..].chars().next().map_or(1, char::len_utf8);
            if end - start <= needle.len() + 200 {
                return Some(html[start..end].to_string());
            }
        }
    }
    None
}

/// Where the page holds the start of `needle`, at least half of it, and goes on differently: what
/// it has there, at most three. Nothing when the start is all markup or found all over the page.
fn closest(html: &str, needle: &str) -> Vec<String> {
    let mut cut = needle.len();
    while cut > 0 && !(needle.is_char_boundary(cut) && html.contains(&needle[..cut])) {
        cut -= 1;
    }
    let start = &needle[..cut];
    let text = start.rsplit('>').next().unwrap_or("");
    if cut * 2 < needle.len() || text.chars().filter(|c| c.is_alphanumeric()).count() < 3 {
        return Vec::new();
    }
    let places: Vec<usize> = html.match_indices(start).map(|(i, _)| i).take(4).collect();
    if places.len() > 3 {
        return Vec::new();
    }
    let mut out: Vec<String> = Vec::new();
    for i in places {
        let tail = &html[i + cut..];
        // To the end of the line or, for text without a tag of its own, of its element.
        let stop = tail.find(|c| c == '\n' || (c == '<' && !needle.contains('<'))).unwrap_or(tail.len());
        let rest: String = tail[..stop].chars().take(needle.len() - cut + 20).collect();
        let has = format!("{start}{rest}");
        if !out.contains(&has) {
            out.push(has);
        }
    }
    out
}

/// Private databases for the tests of a PostgreSQL app.
///
/// A test gets a schema of its own in the database `KUMI_TEST_PG` names (`kumi test` sets
/// it). Creating a schema with the app's tables costs tens of milliseconds, far more than a
/// test, so schemas are made once and used again:
///
/// - Inside a test binary, a finished test hands its connection, with its schema, to the next
///   test, which starts by emptying every table and putting every sequence back to its start.
///   That is one prepared statement and one round trip.
/// - Between test binaries and between runs, the schemas stay in the database. Their names
///   carry a checksum of the SQL they were made from; a test binary that needs one first
///   looks for a free one of its checksum and creates one only when there is none.
///
/// "Free" is an advisory lock: a connection holds the lock of its schema for as long as it
/// lives, and takes it before it creates the schema. Tests that run at the same time, in one
/// binary or in several, therefore hold different schemas and never see each other's rows.
/// A test binary creates at most four; with more tests than that running at once, they take
/// turns. `kumi test` ends by dropping free schemas beyond twelve per app, those of all but
/// the six apps (or versions of an app's schema) used last, and those not used for a day.
///
/// The statements that empty a schema and that move its sequences are worked out once, when
/// the schema is created, and kept in the schema's comment. Reading the catalogs for them on
/// every test would cost more than the test: the catalogs hold every schema that is kept.
mod pg {
    use crate::db::{Conn, DbError, Dialect, Val};
    use crate::postgres::{Config, PgConn, ident, literal};
    use std::sync::{Condvar, Mutex, MutexGuard};
    use std::time::{Duration, Instant};

    /// The advisory-lock class of a test schema; the key is `hashtext(<schema name>)`.
    pub const TEST_LOCK: i64 = 20_261_203;
    /// How long a test waits for another test of its binary to finish before it takes a
    /// schema of its own from the database, and before it goes as far as creating one.
    const WAIT_BEFORE_CLAIM: Duration = Duration::from_millis(3);
    const WAIT_BEFORE_CREATE: Duration = Duration::from_millis(40);
    /// How many schemas one test binary creates at most. A schema costs about a megabyte in
    /// the database and tens of milliseconds to make; beyond this, tests take turns.
    const MAX_CREATED: usize = 4;
    /// Maximum number of broken pooled schemas `open` will drop and retry past before failing.
    const MAX_EMPTY_RETRIES: usize = 32;
    /// Between the parts of a schema's comment: when it was last used, then the statements.
    const PART: &str = "\n-- kumi --\n";

    /// The statements a schema's comment carries.
    #[derive(Clone)]
    struct Recipe {
        /// Empties every table and restarts every sequence with triggers off, so that no
        /// foreign key has to be satisfied on the way and no trigger of the app fires.
        empty: String,
        /// The same for a role that may not switch triggers off: slower.
        truncate: String,
        /// Moves each sequence a column draws from past the highest value in that column.
        sync: String,
    }

    struct Slot {
        conn: PgConn,
        name: String,
        schema_sql: String,
        empty: String,
        sync: String,
        /// True when `create` just built this schema (before its first successful `empty`).
        fresh: bool,
        /// True when a test's seed ran DDL (`DROP`/`ALTER`/`CREATE`/`RENAME`), so this schema
        /// must be dropped on release instead of returned to the pool.
        tainted: bool,
    }

    struct Pool {
        idle: Vec<Slot>,
        /// Connections this process holds, lent or idle.
        total: usize,
        /// Schemas this process created.
        created: usize,
    }

    static POOL: Mutex<Pool> = Mutex::new(Pool { idle: Vec::new(), total: 0, created: 0 });
    static RETURNED: Condvar = Condvar::new();
    static URL_OVERRIDE: Mutex<Option<String>> = Mutex::new(None);

    pub(super) fn set_url(url: Option<String>) {
        let mut cur = URL_OVERRIDE.lock().unwrap_or_else(|e| e.into_inner());
        if *cur != url {
            *cur = url;
            let mut p = pool();
            let dropped = p.idle.len();
            p.idle.clear();
            p.total = p.total.saturating_sub(dropped);
            p.created = p.total;
        }
    }

    fn pool() -> MutexGuard<'static, Pool> {
        POOL.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn connect() -> PgConn {
        let url = URL_OVERRIDE.lock().unwrap_or_else(|e| e.into_inner()).clone().or_else(|| std::env::var("KUMI_TEST_PG").ok()).unwrap_or_else(|| {
            panic!("the tests of a Postgres app need a database: run them with `kumi test`, which provides one, or set KUMI_TEST_PG to a postgres:// URL")
        });
        let cfg = Config::parse(&url).unwrap_or_else(|e| panic!("the test database: {e}"));
        // Many test binaries start at once; when the server is full, a place frees up soon.
        let started = Instant::now();
        let mut said = false;
        loop {
            match PgConn::connect(&cfg) {
                Ok(c) => return c,
                Err(e) if e.0.contains("SQLSTATE 53300") && started.elapsed() < Duration::from_secs(60) => {
                    if !said && started.elapsed() >= Duration::from_secs(3) {
                        said = true;
                        eprintln!("kumi: PostgreSQL test server is at max connections; waiting for a slot...");
                    }
                    std::thread::sleep(Duration::from_millis(100));
                }
                Err(e) => panic!("the test database: {e}"),
            }
        }
    }

    fn now_secs() -> i64 {
        crate::run::now_ms() / 1000
    }

    /// The first part of the name of every schema made from this SQL (and by this recipe).
    fn family(schema_sql: &str) -> String {
        let system = crate::sysschema::system_schema(Dialect::Postgres);
        format!("kumi_t_{}_", &crate::sha::hex(&crate::sha::sha256(format!("4\0{system}\0{schema_sql}").as_bytes()))[..12])
    }

    fn comment(name: &str, r: &Recipe) -> String {
        format!("COMMENT ON SCHEMA {} IS $kumi_comment${}{PART}{}{PART}{}{PART}{}$kumi_comment$", ident(name), now_secs(), r.empty, r.truncate, r.sync)
    }

    fn texts(conn: &mut PgConn, sql: &str) -> Vec<Vec<String>> {
        let rows = conn.query(sql, &[]).unwrap_or_else(|e| panic!("the test database: {e}"));
        rows.into_iter()
            .map(|r| {
                r.into_iter()
                    .map(|v| match v {
                        Val::Text(s) => s,
                        Val::Int(n) => n.to_string(),
                        Val::Float(f) => f.to_string(),
                        Val::Null => String::new(),
                    })
                    .collect()
            })
            .collect()
    }

    /// Order tables children-before-parents using FK edges `(child, parent)` so `DELETE FROM`
    /// clears tables without FK violations and without allocating new `TRUNCATE` relfilenodes.
    fn fk_delete_order(tables: &[String], fk_edges: &[(String, String)]) -> Vec<String> {
        use std::collections::{BTreeMap, BTreeSet};
        let mut children_of: BTreeMap<&str, BTreeSet<&str>> = tables.iter().map(|t| (t.as_str(), BTreeSet::new())).collect();
        let mut parents_of: BTreeMap<&str, BTreeSet<&str>> = tables.iter().map(|t| (t.as_str(), BTreeSet::new())).collect();
        for (child, parent) in fk_edges {
            if child != parent && children_of.contains_key(child.as_str()) && children_of.contains_key(parent.as_str()) {
                children_of.entry(parent.as_str()).or_default().insert(child.as_str());
                parents_of.entry(child.as_str()).or_default().insert(parent.as_str());
            }
        }
        let mut in_deg: BTreeMap<&str, usize> = children_of.iter().map(|(&t, ch)| (t, ch.len())).collect();
        let mut ready: BTreeSet<&str> = in_deg.iter().filter(|&(_, &deg)| deg == 0).map(|(&t, _)| t).collect();
        let mut order = Vec::with_capacity(tables.len());
        while let Some(&t) = ready.iter().next() {
            ready.remove(t);
            order.push(t.to_string());
            if let Some(ps) = parents_of.get(t) {
                for &p in ps {
                    if let Some(deg) = in_deg.get_mut(p) {
                        *deg = deg.saturating_sub(1);
                        if *deg == 0 {
                            ready.insert(p);
                        }
                    }
                }
            }
        }
        if order.len() < tables.len() {
            let placed: BTreeSet<String> = order.iter().cloned().collect();
            for t in tables {
                if !placed.contains(t) {
                    order.push(t.clone());
                }
            }
        }
        order
    }

    /// Read the tables and sequences of the current schema and write its statements.
    fn recipe(conn: &mut PgConn) -> Recipe {
        const HERE: &str = "c.relnamespace = current_schema()::regnamespace";
        let tables: Vec<String> = texts(conn, &format!("SELECT c.oid::regclass::text FROM pg_class c WHERE {HERE} AND c.relkind = 'r' ORDER BY 1"))
            .into_iter()
            .filter_map(|mut r| r.pop())
            .collect();
        let fk_edges: Vec<(String, String)> = texts(
            conn,
            "SELECT conrelid::regclass::text, confrelid::regclass::text FROM pg_constraint \
             WHERE connamespace = current_schema()::regnamespace AND contype = 'f' AND conrelid <> confrelid",
        )
        .into_iter()
        .filter_map(|r| (r.len() >= 2).then(|| (r[0].clone(), r[1].clone())))
        .collect();
        let ordered = fk_delete_order(&tables, &fk_edges);
        let matviews = texts(conn, &format!("SELECT c.oid::regclass::text FROM pg_class c WHERE {HERE} AND c.relkind = 'm' ORDER BY c.oid"));
        let sequences = texts(
            conn,
            &format!("SELECT s.seqrelid::regclass::text, s.seqstart FROM pg_sequence s JOIN pg_class c ON c.oid = s.seqrelid WHERE {HERE} ORDER BY 1"),
        );
        let owned = texts(
            conn,
            &format!(
                "SELECT c.oid::regclass::text, quote_ident(a.attname), pg_get_serial_sequence(c.oid::regclass::text, a.attname) FROM pg_class c JOIN pg_attribute a ON a.attrelid = c.oid \
                 WHERE {HERE} AND c.relkind = 'r' AND a.attnum > 0 AND NOT a.attisdropped AND (a.attidentity <> '' OR a.atthasdef) ORDER BY 1, 2"
            ),
        );
        let restart: Vec<String> = sequences.iter().map(|s| format!("setval({}, {}, false)", literal(&s[0]), s[1])).collect();
        let restart = if restart.is_empty() { "1".to_string() } else { restart.join(", ") };
        // One statement: the setting is made first, because every DELETE asks for it.
        let mut empty = String::from("WITH cfg AS MATERIALIZED (SELECT set_config('session_replication_role', 'replica', true) AS v)");
        for (i, t) in ordered.iter().enumerate() {
            empty.push_str(&format!(", d{i} AS (DELETE FROM {t} WHERE (SELECT v FROM cfg) IS NOT NULL)"));
        }
        empty.push_str(&format!(" SELECT {restart} FROM cfg"));
        // For non-superuser roles: check which tables actually hold rows and `DELETE` them in
        // child-before-parent FK order without allocating new physical relfilenode files on disk.
        // Only if a cycle or user trigger blocks DELETE do we fall back to `TRUNCATE` on the
        // non-empty tables alone.
        let mut truncate = match ordered.is_empty() {
            true => format!("SELECT {restart}"),
            false => {
                let arr = ordered.iter().map(|t| literal(t)).collect::<Vec<_>>().join(", ");
                format!(
                    "DO $kumi_empty$ DECLARE t text; dirty text[] := ARRAY[]::text[]; has_row boolean; BEGIN \
                     FOREACH t IN ARRAY ARRAY[{arr}] LOOP \
                       EXECUTE 'SELECT EXISTS (SELECT 1 FROM ' || t || ' LIMIT 1)' INTO has_row; \
                       IF has_row THEN dirty := array_append(dirty, t); END IF; \
                     END LOOP; \
                     IF array_length(dirty, 1) IS NOT NULL THEN \
                       BEGIN \
                         SET CONSTRAINTS ALL DEFERRED; \
                         FOREACH t IN ARRAY dirty LOOP EXECUTE 'DELETE FROM ' || t; END LOOP; \
                       EXCEPTION WHEN OTHERS THEN \
                         EXECUTE 'TRUNCATE ' || array_to_string(dirty, ', ') || ' RESTART IDENTITY CASCADE'; \
                       END; \
                     END IF; \
                     END $kumi_empty$\n-- then --\nSELECT {restart}"
                )
            }
        };
        let moves: Vec<String> = owned
            .iter()
            .filter(|o| !o[2].is_empty())
            .map(|o| {
                let (table, column, sequence) = (&o[0], &o[1], &o[2]);
                format!(
                    "SELECT setval({}, m) FROM (SELECT GREATEST(MAX({column}), (SELECT CASE WHEN is_called THEN last_value END FROM {sequence})) AS m FROM {table}) x WHERE m IS NOT NULL",
                    literal(sequence)
                )
            })
            .collect();
        let mut sync = if moves.is_empty() { "SELECT 1".to_string() } else { moves.join(" UNION ALL ") };
        if !matviews.is_empty() {
            let refresh: String = matviews.iter().map(|m| format!("REFRESH MATERIALIZED VIEW {}", m[0])).collect::<Vec<_>>().join("; ");
            empty.push_str("\n-- then --\n");
            empty.push_str(&refresh);
            truncate.push_str("\n-- then --\n");
            truncate.push_str(&refresh);
            sync.push_str(";\n");
            sync.push_str(&refresh);
        }
        Recipe { empty, truncate, sync }
    }

    /// Take a free schema of this SQL that is already in the database, if there is one.
    /// The candidates are listed first and only then tried, so no lock is taken on anything else.
    /// Only schemas of the role that is signed in count: on kumi's own development server
    /// every app tests as a role of its own, and another app's schema is not this one's to use
    /// even when it was made from the same SQL.
    fn claim(conn: &mut PgConn, schema_sql: &str) -> Option<(String, Recipe)> {
        let found = conn
            .query(
                "WITH c AS MATERIALIZED (SELECT n.nspname::text AS name, COALESCE(obj_description(n.oid, 'pg_namespace'), '') AS note FROM pg_namespace n WHERE n.nspname LIKE ?1 AND pg_has_role(n.nspowner, 'USAGE') ORDER BY 1) \
                 SELECT name, note FROM c WHERE pg_try_advisory_lock(?2::int, hashtext(name)) LIMIT 1",
                &[Val::Text(format!("{}%", family(schema_sql).replace('_', "\\_"))), Val::Int(TEST_LOCK)],
            )
            .ok()?;
        let (Some(Val::Text(name)), Some(Val::Text(note))) = (found.first()?.first(), found.first()?.get(1)) else { return None };
        let parts: Vec<&str> = note.split(PART).collect();
        let [used, empty, truncate, sync] = parts.as_slice() else { return None };
        let r = Recipe { empty: empty.to_string(), truncate: truncate.to_string(), sync: sync.to_string() };
        let search_path = crate::postgres::ext_search_path(conn, name);
        let mut setup = format!("SET search_path TO {search_path}");
        // The time of use is what keeps a schema from being dropped; once an hour is exact enough.
        if used.parse::<i64>().unwrap_or(0) < now_secs() - 3600 {
            setup.push_str(&format!("; {}", comment(name, &r)));
        }
        conn.batch(&setup).ok()?;
        Some((name.clone(), r))
    }

    /// Make a new schema with the system tables and `schema_sql` in it.
    /// Applies DDL in bounded batches of 20 statements while holding the session advisory lock
    /// so large schemas (100+ tables, 3,000+ lines) never hit Postgres's default
    /// `max_locks_per_transaction = 64`. Drops the schema cleanly on any failure.
    fn create(conn: &mut PgConn, schema_sql: &str) -> (String, Recipe) {
        let name = format!("{}{:016x}", family(schema_sql), crate::run::fresh_seed());
        let q = ident(&name);
        let search_path = crate::postgres::ext_search_path(conn, &name);
        let effective_schema = crate::postgres::strip_installed_extensions(conn, schema_sql);
        let made = conn
            .query("SELECT pg_advisory_lock(?1::int, hashtext(?2))", &[Val::Int(TEST_LOCK), Val::from(name.as_str())])
            .and_then(|_| conn.batch(&format!("{}; SET search_path TO {search_path}", crate::postgres::create_schema(&name))));
        if let Err(e) = made {
            panic!("the test database: cannot create a schema for the tests: {e}");
        }
        let apply = (|| -> Result<Recipe, DbError> {
            conn.batch(&crate::sysschema::system_schema(Dialect::Postgres))?;
            let stmts = super::split_sql_statements(&effective_schema);
            for chunk in stmts.chunks(20) {
                let mut batch = String::from("BEGIN;\n");
                for st in chunk {
                    batch.push_str(st);
                    // The statement splitter trims whitespace, including a newline
                    // that terminated a trailing -- comment in a schema fragment.
                    batch.push_str("\n;\n");
                }
                batch.push_str("COMMIT;");
                conn.batch(&batch)?;
            }
            let r = recipe(conn);
            conn.batch(&comment(&name, &r))?;
            Ok(r)
        })();
        match apply {
            Ok(r) => (name, r),
            Err(e) => {
                let _ = conn.rollback();
                let _ = conn.batch(&format!("DROP SCHEMA IF EXISTS {q} CASCADE"));
                panic!("the test database: failed to load schema.sql into test schema `{name}`: {e}");
            }
        }
    }

    /// Drop this slot's schema while its session still holds the advisory lock, so no subsequent
    /// test (in this process or another) can reclaim a schema mutated by DDL.
    fn drop_slot_schema(slot: &mut Slot) -> bool {
        let _ = slot.conn.rollback();
        if slot.conn.broken() {
            return false;
        }
        let q = ident(&slot.name);
        slot.conn.batch(&format!("DROP SCHEMA IF EXISTS {q} CASCADE")).is_ok()
    }

    /// An idle connection of this process for this SQL, waiting up to `patience` for one.
    /// `own` is how many of the process's connections the caller itself accounts for: with no
    /// others out, nobody can hand one back and there is nothing to wait for.
    fn take(schema_sql: &str, patience: Duration, own: usize) -> Option<Slot> {
        let until = Instant::now() + patience;
        let mut p = pool();
        loop {
            if let Some(i) = p.idle.iter().position(|s| s.schema_sql == schema_sql) {
                return Some(p.idle.swap_remove(i));
            }
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() || p.total <= own {
                return None;
            }
            p = RETURNED.wait_timeout(p, left).unwrap_or_else(|e| e.into_inner()).0;
        }
    }

    /// One more connection for this process, with a free schema from the database or a new
    /// one; or a connection of this process that became idle while this one was being made.
    fn another(schema_sql: &str) -> Slot {
        pool().total += 1;
        let mut conn = connect();
        let started = Instant::now();
        let mut next_notice = Duration::from_secs(5);
        let (name, r, fresh) = loop {
            if let Some((name, r)) = claim(&mut conn, schema_sql) {
                break (name, r, false);
            }
            // Creating a schema costs more than waiting for a test of this binary to finish,
            // and a binary creates only so many: after that its tests take turns, looking
            // now and then for a schema another process has let go.
            let may_create = pool().created < MAX_CREATED;
            if let Some(slot) = take(schema_sql, if may_create { WAIT_BEFORE_CREATE } else { Duration::from_secs(1) }, 1) {
                let mut p = pool();
                p.total = p.total.saturating_sub(1);
                return slot;
            }
            let mut p = pool();
            if p.created < MAX_CREATED {
                p.created += 1;
                drop(p);
                let (name, r) = create(&mut conn, schema_sql);
                break (name, r, true);
            }
            let (total, created) = (p.total, p.created);
            drop(p);
            let elapsed = started.elapsed();
            if elapsed >= next_notice {
                eprintln!(
                    "kumi: waiting for a free PostgreSQL test schema ({}s elapsed; {total} active connections, {created}/{MAX_CREATED} schemas created)...",
                    elapsed.as_secs()
                );
                next_notice = elapsed + Duration::from_secs(15);
            }
            let wait_secs = std::env::var("KUMI_PG_WAIT_SECS").ok().and_then(|v| v.trim().parse::<u64>().ok()).unwrap_or(60).clamp(5, 3600);
            if elapsed >= Duration::from_secs(wait_secs) {
                let mut p = pool();
                p.total = p.total.saturating_sub(1);
                drop(p);
                panic!(
                    "the test database: timed out after {wait_secs}s waiting for a free PostgreSQL test schema \
                     (this binary holds {total} connections and created {MAX_CREATED} schemas; other test processes may be saturating the server). \
                     Raise KUMI_PG_WAIT_SECS, use a dedicated KUMI_TEST_PG / KUMI_PG instance, or lower test parallelism."
                );
            }
        };
        let superuser =
            conn.query("SELECT current_setting('is_superuser')", &[]).is_ok_and(|r| r.first().and_then(|r| r.first()) == Some(&Val::Text("on".into())));
        Slot { conn, name, schema_sql: schema_sql.to_string(), empty: if superuser { r.empty } else { r.truncate }, sync: r.sync, fresh, tainted: false }
    }

    /// Whatever the last test, or the last process, left: an open transaction, rows, used ids.
    fn empty(slot: &mut Slot) -> Result<(), DbError> {
        slot.conn.rollback()?;
        for part in slot.empty.split("\n-- then --\n") {
            if part.starts_with("TRUNCATE") || part.starts_with("REFRESH") || part.starts_with("DO ") {
                slot.conn.batch(part)?;
            } else {
                slot.conn.query(part, &[]).map(|_| ())?;
            }
        }
        Ok(())
    }

    /// A connection to an empty schema with the system tables and `schema_sql` loaded, and the
    /// statement that moves its sequences past seeded ids.
    pub fn open(schema_sql: &str) -> (Box<dyn Conn>, String) {
        let mut empty_failures = 0usize;
        loop {
            let mut slot = match take(schema_sql, WAIT_BEFORE_CLAIM, 0) {
                Some(s) => s,
                None => another(schema_sql),
            };
            // What the last test listened for is not this one's.
            slot.conn.hear(false);
            match empty(&mut slot) {
                Ok(()) => {
                    slot.fresh = false;
                    let sync = slot.sync.clone();
                    return (Box::new(Lent(Some(slot))), sync);
                }
                // A pooled schema whose reset failed (for example after an earlier seed dropped
                // or altered a table) is dropped while we hold its lock so it is never reclaimed,
                // then replaced by a clean schema.
                Err(e) => {
                    let was_fresh = slot.fresh;
                    let schema_name = slot.name.clone();
                    let dropped = drop_slot_schema(&mut slot);
                    drop(slot);
                    let mut p = pool();
                    p.total = p.total.saturating_sub(1);
                    if dropped {
                        p.created = p.created.saturating_sub(1);
                    }
                    drop(p);
                    RETURNED.notify_one();
                    if was_fresh {
                        panic!("the test database: freshly created test schema `{schema_name}` failed reset: {e}");
                    }
                    empty_failures += 1;
                    if empty_failures >= MAX_EMPTY_RETRIES {
                        panic!(
                            "the test database: failed to reset a PostgreSQL test schema after {MAX_EMPTY_RETRIES} attempts (last schema `{schema_name}`): {e}"
                        );
                    }
                }
            }
        }
    }

    /// A connection on loan to one test. Dropping it hands it to the next one.
    struct Lent(Option<Slot>);

    impl Lent {
        fn conn(&mut self) -> &mut PgConn {
            &mut self.0.as_mut().expect("a lent connection").conn
        }
    }

    impl Conn for Lent {
        fn begin(&mut self, write: bool) -> Result<(), DbError> {
            self.conn().begin(write)
        }
        fn commit(&mut self) -> Result<(), DbError> {
            self.conn().commit()
        }
        fn rollback(&mut self) -> Result<(), DbError> {
            self.conn().rollback()
        }
        fn exec(&mut self, sql: &str, args: &[Val]) -> Result<u64, DbError> {
            self.conn().exec(sql, args)
        }
        fn insert(&mut self, sql: &str, args: &[Val]) -> Result<i64, DbError> {
            self.conn().insert(sql, args)
        }
        fn query(&mut self, sql: &str, args: &[Val]) -> Result<Vec<Vec<Val>>, DbError> {
            self.conn().query(sql, args)
        }
        fn query_pipeline(&mut self, queries: &[(&str, &[Val])]) -> Result<Vec<Vec<Vec<Val>>>, DbError> {
            self.conn().query_pipeline(queries)
        }
        fn batch(&mut self, sql: &str) -> Result<(), DbError> {
            self.conn().batch(sql)
        }
        fn broken(&self) -> bool {
            self.0.as_ref().is_none_or(|s| s.conn.broken())
        }
        fn take_topics(&mut self) -> Vec<String> {
            self.conn().take_topics()
        }
        fn track(&mut self, watch: &[(&str, &[&str])]) -> Result<(), DbError> {
            crate::postgres::track(self.conn(), watch)
        }
        fn taint_schema(&mut self) {
            if let Some(slot) = self.0.as_mut() {
                slot.tainted = true;
            }
        }
    }

    impl Drop for Lent {
        fn drop(&mut self) {
            if let Some(mut slot) = self.0.take() {
                if slot.tainted {
                    let dropped = drop_slot_schema(&mut slot);
                    drop(slot);
                    let mut p = pool();
                    p.total = p.total.saturating_sub(1);
                    if dropped {
                        p.created = p.created.saturating_sub(1);
                    }
                    drop(p);
                    RETURNED.notify_one();
                    return;
                }
                let mut p = pool();
                if slot.conn.broken() {
                    p.total = p.total.saturating_sub(1);
                } else {
                    p.idle.push(slot);
                }
                drop(p);
                RETURNED.notify_one();
            }
        }
    }
}

pub use pg::TEST_LOCK;

/// Lightweight in-runtime test runner for generated shard and script test binaries.
/// Replaces statically linking `libtest` (which added ~2.8 MB and ~35–45 ms per edit) while
/// producing the exact output format `kumi test` parses.
pub fn run_suite(tests: &[(&'static str, fn())]) -> ! {
    use std::io::Write;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicUsize, Ordering};

    let filter: Option<String> = std::env::args().skip(1).find(|a| !a.starts_with('-'));
    let matched: Vec<(&'static str, fn())> = tests.iter().copied().filter(|(name, _)| filter.as_deref().is_none_or(|f| name.contains(f))).collect();
    let filtered_out = tests.len() - matched.len();

    thread_local! {
        static PANIC_MSG: std::cell::RefCell<Option<String>> = const { std::cell::RefCell::new(None) };
    }
    std::panic::set_hook(Box::new(|info| {
        let payload = info
            .payload()
            .downcast_ref::<&str>()
            .map(|s| (*s).to_string())
            .or_else(|| info.payload().downcast_ref::<String>().cloned())
            .unwrap_or_else(|| "panic".to_string());
        let loc = info.location().map(|l| format!("thread 'test' panicked at {}:{}:{}:\n", l.file(), l.line(), l.column())).unwrap_or_default();
        PANIC_MSG.with(|slot| *slot.borrow_mut() = Some(format!("{loc}{payload}")));
    }));

    let started = std::time::Instant::now();
    let results: Mutex<Vec<(&'static str, Option<String>)>> = Mutex::new(Vec::with_capacity(matched.len()));
    let run_one = |name: &'static str, f: fn()| {
        PANIC_MSG.with(|slot| *slot.borrow_mut() = None);
        let err = match std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)) {
            Ok(()) => None,
            Err(payload) => {
                let captured = PANIC_MSG.with(|slot| slot.borrow_mut().take());
                Some(captured.unwrap_or_else(|| {
                    payload
                        .downcast_ref::<&str>()
                        .map(|s| (*s).to_string())
                        .or_else(|| payload.downcast_ref::<String>().cloned())
                        .unwrap_or_else(|| "panic".to_string())
                }))
            }
        };
        results.lock().unwrap_or_else(|p| p.into_inner()).push((name, err));
    };

    let max_threads = std::env::var("RUST_TEST_THREADS").ok().and_then(|v| v.parse::<usize>().ok()).filter(|&n| n > 0);
    let threads = max_threads.unwrap_or_else(|| std::thread::available_parallelism().map_or(4, |n| n.get())).min(matched.len());
    if threads <= 1 {
        for &(name, f) in &matched {
            run_one(name, f);
        }
    } else {
        let next = AtomicUsize::new(0);
        std::thread::scope(|scope| {
            for _ in 1..threads {
                scope.spawn(|| {
                    while let Some(&(name, f)) = matched.get(next.fetch_add(1, Ordering::Relaxed)) {
                        run_one(name, f);
                    }
                });
            }
            while let Some(&(name, f)) = matched.get(next.fetch_add(1, Ordering::Relaxed)) {
                run_one(name, f);
            }
        });
    }

    let results = results.into_inner().unwrap_or_else(|p| p.into_inner());
    let mut out = std::io::BufWriter::new(std::io::stdout().lock());
    let _ = writeln!(out, "\nrunning {} tests", matched.len());
    let mut passed = 0usize;
    let mut failed: Vec<(&'static str, String)> = Vec::new();
    for (name, err) in results {
        match err {
            None => {
                passed += 1;
                let _ = writeln!(out, "test {name} ... ok");
            }
            Some(msg) => {
                let _ = writeln!(out, "test {name} ... FAILED");
                failed.push((name, msg));
            }
        }
    }
    if !failed.is_empty() {
        let _ = writeln!(out, "\nfailures:\n");
        for (name, msg) in &failed {
            let _ = writeln!(out, "---- {name} stdout ----\n{msg}\n");
        }
        let _ = writeln!(out, "failures:");
        for (name, _) in &failed {
            let _ = writeln!(out, "    {name}");
        }
    }
    let verdict = if failed.is_empty() { "ok" } else { "FAILED" };
    let _ = writeln!(
        out,
        "\ntest result: {verdict}. {passed} passed; {} failed; 0 ignored; 0 measured; {filtered_out} filtered out; finished in {:.2}s\n",
        failed.len(),
        started.elapsed().as_secs_f64()
    );
    let _ = out.flush();
    std::process::exit(if failed.is_empty() { 0 } else { 101 });
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What a database holds and what it hands out next: the rows of every table, and the
    /// ids two new rows get.
    fn state(t: &mut TestDb) -> (i64, i64, i64, i64, i64) {
        let before = (t.int("SELECT COUNT(*) FROM parents"), t.int("SELECT COUNT(*) FROM children"), t.int("SELECT COUNT(*) FROM kumi_jobs"));
        let p = t.conn.insert("INSERT INTO parents (name) VALUES ('p')", &[]).unwrap();
        let c = t.conn.insert("INSERT INTO children (parent_id) VALUES (?1)", &[Val::Int(p)]).unwrap();
        (before.0, before.1, before.2, p, c)
    }

    #[test]
    fn a_restarted_sqlite_database_is_as_good_as_new() {
        let schema = "CREATE TABLE parents (id INTEGER PRIMARY KEY, name TEXT NOT NULL);
            CREATE TABLE children (id INTEGER PRIMARY KEY AUTOINCREMENT, parent_id INTEGER NOT NULL REFERENCES parents (id));";
        let seed = "INSERT INTO parents (id, name) VALUES (1, 'a'), (2, 'b'); INSERT INTO children (id, parent_id) VALUES (7, 1);";
        let mut fresh = TestDb::open("sqlite", schema);
        fresh.seed(seed);
        let mut used = TestDb::open("sqlite", schema);
        used.seed(seed);
        // Rows in the app's tables and the runtime's, ids handed out, calls counted, the clock moved.
        state(&mut used);
        used.conn.exec("INSERT INTO kumi_jobs (script, payload, run_at_ms) VALUES ('a/b', '{}', 5)", &[]).unwrap();
        used.now_ms = 5;
        let _ = used.env();
        used.restart("sqlite", schema);
        assert!(used.empty.as_ref().is_some_and(|e| e.is_some()), "the database was made anew instead of emptied in place");
        assert_eq!((used.int("SELECT COUNT(*) FROM parents"), used.now_ms, used.env().seed), (0, TEST_NOW_MS, 1));
        used.seed(seed);
        // The same rows and the same next ids as a database that was never used, also for
        // the AUTOINCREMENT column, whose counter outlives its rows unless it is put back.
        assert_eq!(state(&mut used), state(&mut fresh));
        assert_eq!(state(&mut fresh), (3, 2, 0, 4, 9));
        // Foreign keys are enforced again afterwards.
        assert!(used.conn.exec("INSERT INTO children (parent_id) VALUES (99)", &[]).is_err());

        // With a trigger, deleting rows would do more than delete: such a database is made anew.
        let with_trigger = format!(
            "{schema} CREATE TABLE log (id INTEGER PRIMARY KEY, what TEXT NOT NULL); CREATE TRIGGER gone AFTER DELETE ON parents BEGIN INSERT INTO log (what) VALUES ('deleted'); END;"
        );
        let mut t = TestDb::open("sqlite", &with_trigger);
        t.seed(seed);
        t.restart("sqlite", &with_trigger);
        assert_eq!(t.empty, Some(None));
        assert_eq!((t.int("SELECT COUNT(*) FROM parents"), t.int("SELECT COUNT(*) FROM log")), (0, 0));
        // A full-text table keeps its rows in tables of its own: deleting from those row by
        // row breaks the index, so such a schema starts anew too, and still works afterwards.
        let with_index = format!("{schema} CREATE VIRTUAL TABLE words USING fts5(body);");
        let mut t = TestDb::open("sqlite", &with_index);
        t.seed("INSERT INTO words (rowid, body) VALUES (1, 'northwind traders');");
        t.restart("sqlite", &with_index);
        assert_eq!(t.empty, Some(None));
        t.seed("INSERT INTO words (rowid, body) VALUES (2, 'southwind');");
        assert_eq!(t.int("SELECT COUNT(*) FROM words WHERE words MATCH 'southwind'"), 1);
        assert_eq!(t.int("SELECT COUNT(*) FROM words WHERE words MATCH 'northwind'"), 0);
    }

    #[test]
    fn a_property_test_makes_64_calls_in_24_sequences() {
        assert_eq!((0..SEQUENCES).map(sequence_len).sum::<usize>(), 64);
        assert_eq!((0..SEQUENCES).filter(|s| sequence_len(*s) > 2).count(), 4);
    }

    /// The first calls of the sequences, for a script with one id, one `one_of` and two roles.
    fn first_calls(ids: &'static [i64]) -> Vec<(String, i64, String)> {
        (0..SEQUENCES)
            .map(|seq| {
                let mut g = Gen::new(7, seq, ids);
                g.call(0);
                let role = g.pick(&["agent", "admin"]).to_string();
                (role, g.int(1, i64::MAX), g.pick(&["low", "mid", "high"]).to_string())
            })
            .collect()
    }

    #[test]
    fn first_calls_pair_every_seeded_id_with_every_role_and_choice() {
        let calls = first_calls(&[1, 2, 5]);
        for id in [1, 2, 5] {
            for role in ["agent", "admin"] {
                for choice in ["low", "mid", "high"] {
                    assert!(calls.contains(&(role.to_string(), id, choice.to_string())), "no first call as {role} on id {id} with {choice}");
                }
            }
        }
        // An id the field's rules do not allow is not forced on it.
        let mut g = Gen::new(7, 0, &[1, 2, 5]);
        g.call(0);
        assert!((10..=20).contains(&g.int(10, 20)));
        // Without seeded ids the roles and choices are still walked through.
        let none = first_calls(&[]);
        assert!(["agent", "admin"].iter().all(|r| ["low", "mid", "high"].iter().all(|c| none.iter().any(|(role, _, choice)| role == r && choice == c))));
    }

    #[test]
    fn inputs_are_the_same_on_every_run_and_differ_between_sequences_and_scripts() {
        let draw = |script: u64, seq: usize| {
            let mut g = Gen::new(script, seq, &[1, 2, 3]);
            (0..sequence_len(seq))
                .map(|n| {
                    g.call(n);
                    (g.int(1, 1_000_000), g.text(1, 40), g.flag(), g.given(), g.range(1, 4))
                })
                .collect::<Vec<_>>()
        };
        assert_eq!(draw(11, 5), draw(11, 5));
        assert_ne!(draw(11, 5), draw(11, 11), "two sequences of one script made the same calls");
        assert_ne!(draw(11, 5), draw(12, 5), "two scripts made the same calls");
        // After the first call, ids of the seed keep coming up, among other values.
        let mut g = Gen::new(3, 0, &[4, 9]);
        g.call(1);
        let drawn: Vec<i64> = (0..400).map(|_| g.int(1, 1_000_000)).collect();
        let seeded = drawn.iter().filter(|n| [4, 9].contains(n)).count();
        assert!((120..=280).contains(&seeded), "{seeded} of 400 inputs named a seeded id");
        assert!(drawn.contains(&1) && drawn.contains(&1_000_000) && drawn.iter().any(|n| *n > 1000 && *n < 1_000_000));
    }

    #[test]
    fn seed_ddl_detection_and_sqlite_drop_table_isolation() {
        assert!(SeedKind::Ddl == seed_kind("DROP TABLE optional_tbl;"));
        assert!(SeedKind::Ddl == seed_kind("-- leading comment\n  ALTER TABLE items ADD COLUMN x INT;"));
        assert!(SeedKind::Ddl == seed_kind("INSERT INTO items (name) VALUES ('ok'); /* note */ CREATE TABLE tmp (id INT);"));
        assert!(SeedKind::Rows == seed_kind("INSERT INTO items (name) VALUES ('DROP TABLE items');"));
        assert!(SeedKind::Rows == seed_kind("-- DROP TABLE items\nINSERT INTO items (name) VALUES ('ok');"));

        let schema = "CREATE TABLE items (id INTEGER PRIMARY KEY, name TEXT NOT NULL); CREATE TABLE optional_tbl (id INTEGER PRIMARY KEY);";
        // Dropping a table in one SQLite test must not poison the recycled DB for the next test
        // on the same thread, nor break `restart()`.
        {
            let mut db = TestDb::open("sqlite", schema);
            db.seed_from("example 1", "DROP TABLE optional_tbl;");
            assert!(db.conn.query("SELECT COUNT(*) FROM optional_tbl", &[]).is_err());
        }
        let mut next = TestDb::open("sqlite", schema);
        assert_eq!(next.int("SELECT COUNT(*) FROM optional_tbl"), 0);
        next.seed("DROP TABLE optional_tbl;");
        next.restart("sqlite", schema);
        assert_eq!(next.int("SELECT COUNT(*) FROM optional_tbl"), 0);
    }

    #[test]
    fn html_preview_keeps_small_pages_and_truncates_large_ones() {
        assert_eq!(html_preview("<p>hello</p>", None), "<p>hello</p>");
        let big = format!("<div>{}NEEDLE{}</div>", "a".repeat(2000), "b".repeat(2000));
        let p_miss = html_preview(&big, None);
        assert!(p_miss.contains("bytes total; truncated") && p_miss.len() < 1800, "{p_miss}");
        let p_hit = html_preview(&big, Some("NEEDLE"));
        assert!(p_hit.contains("NEEDLE") && p_hit.contains("omitted before match") && p_hit.len() < 1200, "{p_hit}");
    }

    #[test]
    fn html_misses_names_every_miss_and_what_the_page_has_instead() {
        let page = "<h1>Invoice #1</h1>\n<p>Due 2026-10-21</p>\n<p>Tom &amp; Jerry</p>\n<td>Total</td> <td>300</td>\n<b>x</b>";
        let say = |contains: &[&str], lacks: &[&str]| html_misses("the page", page, contains, lacks);
        assert_eq!(say(&["Invoice #1", "300"], &["nope"]), None);
        // Another form of it: the page's own text, and no page.
        assert_eq!(say(&["invoice #1"], &[]).unwrap(), "the page does not contain \"invoice #1\", but it has \"Invoice #1\"");
        assert_eq!(say(&["Tom & Jerry"], &[]).unwrap(), "the page does not contain \"Tom & Jerry\", but it has \"Tom &amp; Jerry\"");
        assert_eq!(say(&["Total 300"], &[]).unwrap(), "the page does not contain \"Total 300\", but it has \"Total</td> <td>300\"");
        assert_eq!(say(&["<h1> invoice #1</h1>"], &[]).unwrap(), "the page does not contain \"<h1> invoice #1</h1>\", but it has \"<h1>Invoice #1</h1>\"");
        // What comes closest, and the page.
        assert_eq!(say(&["Due 2026-10-22"], &[]).unwrap(), format!("the page does not contain \"Due 2026-10-22\" (closest: \"Due 2026-10-21\"):\n{page}"));
        assert_eq!(say(&["<li>Ann</li>"], &[]).unwrap(), format!("the page does not contain \"<li>Ann</li>\":\n{page}"));
        assert_eq!(say(&[], &["300"]).unwrap(), format!("the page contains \"300\", which the example says it must not:\n{page}"));
        // Every miss in one message, the page once and last.
        assert_eq!(
            say(&["invoice #1", "Ann", "Bob"], &["Jerry"]).unwrap(),
            format!(
                "the page does not contain \"invoice #1\", but it has \"Invoice #1\"\nthe page does not contain \"Ann\"\nthe page does not contain \"Bob\"\nthe page contains \"Jerry\", which the example says it must not:\n{page}"
            )
        );
        // Characters that grow or shrink in small letters, and cuts between bytes.
        for (html, needle) in
            [("<p>İSTANBUL ẞ</p>", "i̇stanbul ß"), ("<p>æble 日本</p>", "Æble 日 本"), ("<p>日本語</p>", "日本人"), ("", "x"), ("<", "<a>"), ("a<b", "A b c d")]
        {
            assert!(html_misses("the page", html, &[needle], &[]).is_some(), "{html} {needle}");
        }
        // A start that is all over the page is no hint.
        let list = "<li>Item 1</li>".repeat(9);
        assert!(!html_misses("the page", &list, &["Item 2"], &[]).unwrap().contains("closest"));
    }

    #[test]
    fn a_failure_says_which_sequence_and_call_and_lists_the_inputs() {
        let mut t = Trace::new("scripts/a/b/spec.toml", "seed.sql", 6);
        t.call("Input { id: 2 } as None".to_string());
        t.call("Input { id: 3 } as None".to_string());
        let text = t.fail("invariant broken: x");
        assert!(text.starts_with("scripts/a/b/spec.toml, property test, sequence 7 of 24, call 2: invariant broken: x\n"), "{text}");
        assert!(text.contains("holding the rows of seed.sql:\n    1. Input { id: 2 } as None\n    2. Input { id: 3 } as None\n"), "{text}");
    }
}
