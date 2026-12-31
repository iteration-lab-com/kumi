//! SQLite driver.
//!
//! SQLite has one writer at a time. A server therefore keeps one connection for writing, and
//! the write transactions of all its other connections take turns on it, in arrival order
//! (`Writers`). Reads stay on each connection's own handle and never wait for a writer.
use crate::db::{Arg, Backend, Conn, DbError, Dialect, RowRef, Val};
use crate::gate::Gate;
use rusqlite::hooks::{PreUpdateCase, Wal};
use rusqlite::types::{ToSqlOutput, Value, ValueRef};
use std::collections::BTreeSet;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, Weak};
use std::thread::Thread;
use std::time::{Duration, Instant};

pub struct Sqlite {
    pub c: rusqlite::Connection,
    /// Live-update topics touched since the last `take_topics`: `table` and `table.column=value`.
    topics: Arc<Mutex<BTreeSet<String>>>,
    /// The writers of one server, shared by every connection its backend opens. A connection
    /// without them (setup, tests, a database in memory) writes on its own handle.
    writers: Option<Arc<Writers>>,
    /// Writers held aside while this connection is running `setup::prepare_keeping`, moved
    /// into `writers` by `activate_for_server` so the setup connection can enter the pool.
    pending_writers: Option<Arc<Writers>>,
    /// The server's write connection, while this connection has the writers' turn. Everything
    /// it runs meanwhile runs there, so a transaction reads what it wrote.
    turn: Option<Box<Sqlite>>,
    /// Tells this connection from the others of its server.
    id: u64,
    /// True once `watch()` registered at least one table on this connection, or it was handed
    /// what a write connection had recorded: `topics` may hold something.
    watched: bool,
    /// True once `watch()` put its hook on `self.c` itself.
    hooked: bool,
    /// True while a transaction was started on `self.c` directly (fast path for `rollback`).
    in_tx: bool,
    /// Optional lightweight dirty-table set populated via `sqlite3_update_hook` for fast test resets.
    dirty: Option<Arc<Mutex<BTreeSet<String>>>>,
    /// True inside a test database's mark (`Conn::mark`): a savepoint is open around everything
    /// that runs here, and this connection's transactions are savepoints inside it.
    marked: bool,
    /// True while the read transaction of a round is open on `self.c` (`Conn::join_round`).
    /// Starting and ending a read transaction in WAL mode costs about as much as two small
    /// indexed queries, so the reads a server's thread has waiting share one.
    round: bool,
    /// Set while this reader of a large database has not mapped it: the calls it has read for
    /// since when.
    unmapped: Option<(u32, Instant)>,
}

/// As long as SQLite itself waits for a lock (`busy_timeout`).
const WRITE_WAIT: Duration = Duration::from_secs(5);

fn next_id() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

/// A lock that is never held across code that can panic. Should a holder have died all the
/// same, what the lock guards is still whole.
fn locked<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

fn locked_out() -> DbError {
    DbError("database is locked: another write did not finish in time".into())
}

/// `BEGIN`, `COMMIT` and `ROLLBACK`: prepared once per connection, not on every call.
fn stmt(c: &rusqlite::Connection, sql: &str) -> Result<(), DbError> {
    c.prepare_cached(sql).and_then(|mut st| st.raw_execute()).map(|_| ()).map_err(e)
}

fn e(err: rusqlite::Error) -> DbError {
    DbError(err.to_string())
}

impl rusqlite::ToSql for Val {
    fn to_sql(&self) -> rusqlite::Result<ToSqlOutput<'_>> {
        Ok(match self {
            Val::Null => ToSqlOutput::Owned(Value::Null),
            Val::Int(n) => ToSqlOutput::Owned(Value::Integer(*n)),
            Val::Float(f) => ToSqlOutput::Owned(Value::Real(*f)),
            Val::Text(s) => ToSqlOutput::Borrowed(ValueRef::Text(s.as_bytes())),
        })
    }
}

impl rusqlite::ToSql for Arg<'_> {
    fn to_sql(&self) -> rusqlite::Result<ToSqlOutput<'_>> {
        Ok(match self {
            Arg::Null => ToSqlOutput::Owned(Value::Null),
            Arg::Int(n) => ToSqlOutput::Owned(Value::Integer(*n)),
            Arg::Float(f) => ToSqlOutput::Owned(Value::Real(*f)),
            Arg::Text(s) => ToSqlOutput::Borrowed(ValueRef::Text(s.as_bytes())),
            Arg::Owned(s) => ToSqlOutput::Borrowed(ValueRef::Text(s.as_bytes())),
        })
    }
}

/// Whether a checkpoint's syncs go all the way to the disk on this system by themselves.
///
/// With `synchronous=NORMAL` a commit syncs nothing; a checkpoint syncs the log before it
/// copies it into the database and the database after. That order is what keeps the database
/// whole when the power fails: the pages a checkpoint overwrites are safe in the log first.
/// On Linux `fsync` returns when the data is on the disk. On Apple's systems it returns when
/// the data has been handed to the drive, which may still hold it in its cache and write it in
/// another order; only `F_FULLFSYNC` waits for the drive. SQLite asks for that at checkpoints
/// under `PRAGMA checkpoint_fullfsync`, which is off unless set and does nothing where the
/// system has no such call.
const FULL_SYNC_AT_CHECKPOINTS: bool = cfg!(target_vendor = "apple");

/// The page cache of a server's write connection: SQLite's own default of two megabytes.
///
/// There is one of these however many readers there are, and what it holds is different: a
/// transaction that sums an order's lines reads each line from another page once the lines
/// have come in over time, and every write goes back to the same indexes. With a reader's
/// half megabyte those pages were read again in nearly every transaction. (Measured under 12
/// seconds of inserts, on a database that grew from 2 to 25 MB: a quarter more writes per
/// second for 1.5 MB of memory. Four megabytes added nothing to that.)
const WRITER_CACHE: &str = "PRAGMA cache_size=-2000;";

/// A reader of a large database maps the file once it reads for this many calls in `BUSY_WITHIN`.
///
/// The mapping saves a busy reader a system call a page. It also brings what lies around each
/// page into memory, once for the file and once more in what the process is said to use for
/// every reader: four requests to a site of 13 MB read 6.3 MB of it from the disk, and 1.1
/// without a mapping. A server that is asked for a page now and then keeps to the 1.1, and a
/// page that walks a whole table then takes about a millisecond longer.
const BUSY_CALLS: u32 = 16;
const BUSY_WITHIN: Duration = Duration::from_secs(1);

/// The page cache of such a reader until then: four pages. What a cache has held stays with the
/// process when the mapping takes its place, and at this rate a page costs a read each time.
const UNMAPPED: &str = "PRAGMA cache_size=-16;";

/// Up to 32 MiB of clean pages shared through the system, and the page cache of every reader
/// for the rest. SQLite alone opens and maps the file and checks the log.
const MAPPED: &str = "PRAGMA main.mmap_size=33554432; PRAGMA cache_size=-500;";

/// What every connection to a file is set to. How long to wait for a lock comes first: going
/// over to WAL takes one, and with no wait set yet a second process that is just doing the
/// same makes the open fail at once.
const OPENED: &str = "PRAGMA busy_timeout=5000; PRAGMA journal_mode=WAL; PRAGMA synchronous=NORMAL; PRAGMA foreign_keys=ON; PRAGMA temp_store=MEMORY; PRAGMA cache_size=-500; PRAGMA cache_spill=-4000;";

impl Sqlite {
    /// Open a database file with the settings a server wants: WAL, foreign keys on, a busy timeout.
    ///
    /// Half a megabyte of pages per connection, not SQLite's two: what a request reads again and
    /// again (the upper pages of a few indexes) fits, and the system keeps the rest of the file
    /// in memory once for all connections. The one write connection has more (`WRITER_CACHE`).
    /// A transaction may still change 4 MB of pages before any of them has to be written ahead
    /// of its commit.
    pub fn open(path: &str) -> Result<Sqlite, DbError> {
        let c = rusqlite::Connection::open(path).map_err(e)?;
        c.execute_batch(OPENED).map_err(e)?;
        if FULL_SYNC_AT_CHECKPOINTS {
            // Every connection: one that checkpoints by itself (`KUMI_SQLITE_CHECKPOINT=inline`,
            // a connection that closes last) must sync as the checkpoint thread does.
            c.execute_batch("PRAGMA checkpoint_fullfsync=ON;").map_err(e)?;
        }
        keep_plans(&c).map_err(e)?;
        c.set_prepared_statement_cache_capacity(256);
        Ok(Sqlite {
            c,
            topics: Arc::default(),
            writers: None,
            pending_writers: None,
            turn: None,
            id: next_id(),
            watched: false,
            hooked: false,
            in_tx: false,
            dirty: None,
            marked: false,
            round: false,
            unmapped: None,
        })
    }
    /// Small indexed reads are faster in SQLite's own page cache. Once the file exceeds twice
    /// a cache of 4,000 KB, a reader maps it as soon as it is busy (`BUSY_CALLS`). Whether it is
    /// a large file is decided once, as a reader enters service.
    fn tune_reader(&mut self) -> Result<(), DbError> {
        let pages: i64 = self.c.query_row("PRAGMA main.page_count", [], |row| row.get(0)).map_err(e)?;
        let size: i64 = self.c.query_row("PRAGMA main.page_size", [], |row| row.get(0)).map_err(e)?;
        if pages.saturating_mul(size) > 2 * 4000 * 1024 {
            self.c.execute_batch(UNMAPPED).map_err(e)?;
            self.unmapped = Some((0, Instant::now()));
        }
        Ok(())
    }
    /// `BEGIN` for reading, on this connection itself. Between two transactions is the one
    /// place where the file may be mapped.
    fn begin_read(&mut self) -> Result<(), DbError> {
        if let Some((calls, since)) = self.unmapped
            && calls >= BUSY_CALLS
        {
            self.unmapped = if since.elapsed() < BUSY_WITHIN {
                // Without a mapping the reader goes on as it is.
                let _ = self.c.execute_batch(MAPPED);
                None
            } else {
                Some((0, Instant::now()))
            };
        }
        stmt(&self.c, "BEGIN")
    }

    /// A private in-memory database, used by tests.
    pub fn memory() -> Sqlite {
        let c = rusqlite::Connection::open_in_memory().expect("in-memory SQLite");
        c.execute_batch("PRAGMA foreign_keys=ON;").expect("pragma");
        keep_plans(&c).expect("query planner setting");
        c.set_prepared_statement_cache_capacity(256);
        Sqlite {
            c,
            topics: Arc::default(),
            writers: None,
            pending_writers: None,
            turn: None,
            id: next_id(),
            watched: false,
            hooked: false,
            in_tx: false,
            dirty: None,
            marked: false,
            round: false,
            unmapped: None,
        }
    }
    /// Record every table modified by INSERT/UPDATE/DELETE on this connection so `TestDb::restart`
    /// only clears tables that were actually touched (O(touched) instead of O(all tables)).
    pub fn enable_dirty_tracking(&mut self) {
        let set: Arc<Mutex<BTreeSet<String>>> = Arc::default();
        let sink = Arc::clone(&set);
        let _ = self.c.update_hook(Some(move |_action, _db: &str, table: &str, _rowid: i64| {
            let mut guard = sink.lock().unwrap_or_else(|e| e.into_inner());
            if !guard.contains(table) {
                guard.insert(table.to_string());
            }
        }));
        self.dirty = Some(set);
    }
    /// True when lightweight dirty-table tracking is active on this connection.
    pub fn has_dirty_tracking(&self) -> bool {
        self.dirty.is_some()
    }
    /// Copy an existing in-memory SQLite database via SQLite's online backup API.
    pub fn clone_from(src: &rusqlite::Connection) -> Sqlite {
        let mut dst = Sqlite::memory();
        {
            let b = rusqlite::backup::Backup::new(src, &mut dst.c).expect("sqlite backup init");
            b.step(-1).expect("sqlite backup step");
        }
        dst
    }
}

/// Make a prepared statement's plan independent of the values bound to it (SQLite's "query
/// planner stability guarantee"). Without it, a statement whose plan looked at a bound
/// value is planned again after its bindings are cleared, and the statement cache clears
/// them each time a statement goes back to it: such a query was prepared again on every
/// call (measured: 14 µs a call instead of 3 for a lookup over two tables by primary key).
/// The price: a `LIKE` or `GLOB` whose pattern is an argument does not use an index, and
/// index statistics from `ANALYZE` are not weighed against the bound values.
fn keep_plans(c: &rusqlite::Connection) -> rusqlite::Result<()> {
    c.set_db_config(rusqlite::config::DbConfig::SQLITE_DBCONFIG_ENABLE_QPSG, true).map(|_| ())
}

impl Sqlite {
    /// Track changes for live updates. `watch` lists each table some live page reads and the
    /// columns pages key on. Every changed row adds the topic `table`, plus `table.column=value`
    /// for the old and the new value of each watched column.
    pub fn watch(&mut self, watch: &[(&str, &[&str])]) -> Result<(), DbError> {
        self.watch_gated(watch, None)
    }

    fn watch_gated(&mut self, watch: &[(&str, &[&str])], live_open: Option<Arc<AtomicUsize>>) -> Result<(), DbError> {
        if watch.is_empty() {
            return Ok(());
        }
        self.watched = true;
        self.hooked = true;
        struct WatchedTable {
            name: String,
            cols: Vec<(i32, String)>,
            always: bool,
        }
        let flags_table = crate::flags::kept();
        let mut tables: Vec<WatchedTable> = Vec::new();
        for (table, cols) in watch {
            let mut idx = Vec::new();
            if !cols.is_empty() {
                let names: Vec<String> = {
                    // `table_xinfo`, not `table_info`: the hook below counts generated columns, and
                    // `table_info` leaves them out, which would shift every column after one.
                    let mut st = self.c.prepare(&format!("SELECT name FROM pragma_table_xinfo('{}') ORDER BY cid", table.replace('\'', "''"))).map_err(e)?;
                    let rows = st.query_map([], |r| r.get::<_, String>(0)).map_err(e)?;
                    rows.collect::<Result<_, _>>().map_err(e)?
                };
                for col in cols.iter() {
                    let i = names.iter().position(|n| n == col).ok_or_else(|| DbError(format!("live: no column {table}.{col}")))?;
                    idx.push((i as i32, col.to_string()));
                }
            }
            let always = *table == crate::run::SESSION_ENDS || flags_table.is_some_and(|f| f == *table) || crate::cache::is_cached_table(table);
            tables.push(WatchedTable { name: table.to_string(), cols: idx, always });
        }
        let topics = self.topics.clone();
        // Reusable scratch buffer so multi-row UPDATE/INSERT/DELETE statements touching thousands
        // of rows in the same table/key do zero heap allocations after the first row.
        let mut scratch = String::with_capacity(64);
        self.c
            .preupdate_hook(Some(move |_action, _db: &str, table: &str, case: &PreUpdateCase| {
                let Some(wt) = tables.iter().find(|t| t.name == table) else { return };
                if !wt.always && live_open.as_ref().is_some_and(|n| n.load(Ordering::Acquire) == 0) {
                    return;
                }
                let mut set = locked(&topics);
                if !set.contains(table) {
                    set.insert(table.to_string());
                }
                if wt.cols.is_empty() {
                    return;
                }
                let mut record_val = |col: &str, v: rusqlite::Result<ValueRef<'_>>| {
                    use std::fmt::Write as _;
                    let Ok(val) = v else { return };
                    scratch.clear();
                    match val {
                        ValueRef::Integer(n) => {
                            let _ = write!(&mut scratch, "{table}.{col}={n}");
                        }
                        ValueRef::Text(t) => {
                            scratch.push_str(table);
                            scratch.push('.');
                            scratch.push_str(col);
                            scratch.push('=');
                            scratch.push_str(&String::from_utf8_lossy(t));
                        }
                        _ => return,
                    }
                    if !set.contains(scratch.as_str()) {
                        set.insert(scratch.clone());
                    }
                };
                for (i, col) in &wt.cols {
                    match case {
                        PreUpdateCase::Insert(n) => record_val(col, n.get_new_column_value(*i)),
                        PreUpdateCase::Delete(o) => record_val(col, o.get_old_column_value(*i)),
                        PreUpdateCase::Update { old_value_accessor: o, new_value_accessor: n } => {
                            let old = o.get_old_column_value(*i);
                            let new = n.get_new_column_value(*i);
                            let same = matches!(
                                (&old, &new),
                                (Ok(ValueRef::Integer(a)), Ok(ValueRef::Integer(b))) if a == b
                            ) || matches!(
                                (&old, &new),
                                (Ok(ValueRef::Text(a)), Ok(ValueRef::Text(b))) if a == b
                            );
                            record_val(col, old);
                            if !same {
                                record_val(col, new);
                            }
                        }
                        PreUpdateCase::Unknown => {}
                    }
                }
            }))
            .map_err(e)
    }
}

/// When the write-ahead log is copied into the database, and when it is started over.
#[derive(Clone, Copy)]
struct Tuning {
    /// How long a writer waits for its turn before it gives up.
    wait: Duration,
    /// The log is checkpointed each time it has grown by this many pages. 1,000 is SQLite's
    /// own default (`wal_autocheckpoint`), so the log is synced to disk as often as it would
    /// be without any of this.
    checkpoint_pages: u32,
    /// From this length on the log is started over...
    restart_pages: u32,
    /// ...but not more often than this, because every writer waits while that happens...
    restart_every: Duration,
    /// ...unless the log has reached this length.
    restart_max_pages: u32,
    /// Writers are slowed once the log holds this many pages that no checkpoint has seen.
    ahead_pages: u32,
}

/// With 4 KB pages, start looking for a restart at 16 MB. Under continuous load
/// aim for 64 MB with competing writers, or 256 MB with just one writer.
const TUNING: Tuning = Tuning {
    wait: WRITE_WAIT,
    checkpoint_pages: 1000,
    restart_pages: 4000,
    restart_every: Duration::from_secs(1),
    restart_max_pages: 64_000,
    ahead_pages: 2000,
};

impl Tuning {
    /// When writers compete (e.g. jobs and HTTP), prefer a gap between commits.
    /// If one never comes, restart in smaller chunks so less work builds up for
    /// the final sync. A slow restart puts the next one off until the log grows long.
    fn restart_due(&self, log: u32, caught_up: bool, contended: bool, since: Duration, stalled: Duration) -> bool {
        if log < self.restart_pages {
            return false;
        }
        let limit = if contended { self.restart_max_pages / 4 } else { self.restart_max_pages };
        if log >= limit {
            return since >= self.restart_every / 10;
        }
        (!contended || caught_up) && since >= self.restart_every.max(stalled * 100)
    }
}

/// The longest a turn is drawn out for the checkpoints' sake (see `Checkpoints::delay`).
const PACE_MAX: Duration = Duration::from_micros(500);

/// The same while the checkpoint thread catches up to start the log over: that is over in
/// a few passes, and writers that wait in line should hardly notice it.
const PACE_CATCHING_UP: Duration = Duration::from_micros(150);

/// Pauses shorter than this are saved up.
const PACE_STEP: Duration = Duration::from_micros(250);

/// The writers of one server: the line they wait in, the connection they share, and the
/// thread that checkpoints behind them.
///
/// **One connection.** A connection that was not the last one to write has to throw its page
/// cache away and read the pages again, and each has statements of its own to prepare. One
/// connection that every write transaction runs on keeps both.
///
/// **Turns in arrival order.** SQLite's own lock is polled with growing sleeps, in no order.
/// Writers wait in line here first, and the write connection goes from one to the next. A
/// writer that is about to commit wakes the next one, so that it is running by the time the
/// connection is free (`Gate::wake_next`).
///
/// **Checkpoints behind the writers.** Left alone, SQLite copies the log into the database
/// inside the commit that made the log 1,000 pages long, with two `fsync` calls, and here
/// every other writer would wait for those. Instead a thread of its own checkpoints each
/// time the log has grown by 1,000 pages, while writers go on. Only starting the log over
/// needs writers to stand still (SQLite cannot do it otherwise): for that the thread takes a
/// turn in the line like a writer, with the database synced just before so that little is left
/// to do in it. When writers compete, prefer a gap until the log grows long.
///
/// **Writers do not outrun the disk.** A writer only writes to memory; a checkpoint has to get
/// it to disk. A disk that is slower than the writers for a moment would leave a backlog that
/// the next restart of the log has to sync while every writer waits (measured: a second for
/// 120 MB). So a turn ends with a short pause once the log holds more than
/// `Tuning::ahead_pages` that no checkpoint has seen, longer the further ahead the writers
/// are, and before the log is started over the thread first catches up while writers, slowed
/// a little more, still go on. The log's last pages reach the disk a few thousand pages
/// later than they would with SQLite's own checkpoints, which stop the writers every 1,000.
struct Writers {
    line: Gate,
    /// The write connection while nobody has the turn. Opened at the first write.
    parked: Mutex<Option<Box<Sqlite>>>,
    /// Which connection id currently holds the write turn (`0` when free).
    holder: AtomicU64,
    /// Interrupt handle for the single write connection, created once in `open`.
    write_stop: Mutex<Option<rusqlite::InterruptHandle>>,
    path: String,
    watch: Vec<(String, Vec<String>)>,
    /// Shared open-live-stream count from the server so live-only hooks skip work when zero.
    live_open: OnceLock<Arc<AtomicUsize>>,
    tuning: Tuning,
    /// `None` leaves checkpoints to SQLite, inside commits (`KUMI_SQLITE_CHECKPOINT=inline`).
    checkpoints: Option<Checkpoints>,
}

struct Checkpoints {
    /// Pages in the log after the latest commit, as SQLite reports them to the write connection.
    log: Arc<AtomicU32>,
    /// How long the log was when the last checkpoint looked at it.
    seen: AtomicU32,
    /// A commit asked for a checkpoint.
    asked: AtomicBool,
    /// At least one turn ended with another writer waiting since the last pass.
    contended: AtomicBool,
    /// Give a passive checkpoint a head start on the final sync. Only the next
    /// writer waits for it, with a deadline even if the disk is slow.
    flush_wait_ms: AtomicU32,
    flushed: Gate,
    /// The thread is catching up in order to start the log over: writers are slowed sooner.
    draining: AtomicBool,
    /// The last checkpoint failed. Writers are not slowed for a checkpoint that does not come.
    failing: AtomicBool,
    /// Microseconds of pause that writers have not taken yet; below zero after a sleep that
    /// took longer than asked.
    owed: AtomicI64,
    stop: AtomicBool,
    started: AtomicBool,
    thread: Mutex<Option<Thread>>,
    /// How often the log was started over, for tests: by the checkpoint thread in a writer's
    /// turn, or by SQLite itself, which writes the next commit at the start of the log once
    /// a checkpoint has copied all of it and no reader is in it. The second is the usual one
    /// where checkpoints keep up with the writers.
    restarts: Arc<AtomicU32>,
}

impl Writers {
    fn new(path: &str, watch: &[(String, Vec<String>)], tuning: Tuning, inline: bool) -> Writers {
        let checkpoints = (!inline).then(|| Checkpoints {
            log: Arc::default(),
            seen: AtomicU32::new(0),
            asked: AtomicBool::new(false),
            contended: AtomicBool::new(false),
            flush_wait_ms: AtomicU32::new(0),
            flushed: Gate::new(1),
            draining: AtomicBool::new(false),
            failing: AtomicBool::new(false),
            owed: AtomicI64::new(0),
            stop: AtomicBool::new(false),
            started: AtomicBool::new(false),
            thread: Mutex::new(None),
            restarts: Arc::default(),
        });
        Writers {
            line: Gate::new(1),
            parked: Mutex::new(None),
            holder: AtomicU64::new(0),
            write_stop: Mutex::new(None),
            path: path.to_string(),
            watch: watch.to_vec(),
            live_open: OnceLock::new(),
            tuning,
            checkpoints,
        }
    }

    /// Track on `c` the changes that live pages watch.
    fn watch_on(&self, c: &mut Sqlite) -> Result<(), DbError> {
        if self.watch.is_empty() {
            return Ok(());
        }
        let cols: Vec<Vec<&str>> = self.watch.iter().map(|(_, c)| c.iter().map(|x| x.as_str()).collect()).collect();
        let watch: Vec<(&str, &[&str])> = self.watch.iter().zip(&cols).map(|((t, _), c)| (t.as_str(), c.as_slice())).collect();
        c.watch_gated(&watch, self.live_open.get().cloned())
    }

    fn open(&self) -> Result<Box<Sqlite>, DbError> {
        let mut c = Sqlite::open(&self.path)?;
        c.c.execute_batch(WRITER_CACHE).map_err(e)?;
        self.watch_on(&mut c)?;
        if let Some(ck) = &self.checkpoints {
            // A hook of our own takes the place of SQLite's automatic checkpoint on this
            // connection: a commit only reports how long the log is now.
            let (log, restarts) = (ck.log.clone(), ck.restarts.clone());
            c.c.wal_hook(Some(move |_: &mut Wal, pages: std::ffi::c_int| {
                // A log shorter than after the commit before was started over by SQLite.
                if log.swap(pages.max(0) as u32, Ordering::Relaxed) > pages.max(0) as u32 {
                    restarts.fetch_add(1, Ordering::Relaxed);
                }
                Ok(())
            }))
            .map_err(e)?;
        }
        *locked(&self.write_stop) = Some(c.c.get_interrupt_handle());
        Ok(Box::new(c))
    }

    /// Never open and close a second file descriptor behind SQLite's back:
    /// on Unix that can release this process's advisory locks on the database.
    /// The gate protects lazy creation and excludes active transactions.
    fn data_version(&self) -> Option<(u64, i64)> {
        let _slot = self.line.hold(Duration::ZERO)?;
        let mut parked = locked(&self.parked);
        if parked.is_none() {
            *parked = Some(self.open().ok()?);
        }
        let conn = parked.as_ref()?;
        let mut stmt = conn.c.prepare_cached("PRAGMA main.data_version").ok()?;
        Some((conn.id, stmt.query_row([], |r| r.get(0)).ok()?))
    }

    /// Wait for the turn and take the write connection. Every `Ok` is matched by one `give`.
    fn take(self: &Arc<Self>, id: u64) -> Result<Box<Sqlite>, DbError> {
        if !self.line.enter(self.tuning.wait) {
            return Err(locked_out());
        }
        if let Some(ck) = &self.checkpoints
            && ck.flush_wait_ms.load(Ordering::Acquire) != 0
        {
            let ms = ck.flush_wait_ms.swap(0, Ordering::AcqRel);
            if ms != 0 {
                drop(ck.flushed.hold(Duration::from_millis(ms.into())));
            }
        }
        let parked = locked(&self.parked).take();
        let conn = match parked.map_or_else(|| self.open(), Ok) {
            Ok(conn) => conn,
            Err(e) => {
                self.line.leave();
                return Err(e);
            }
        };
        self.holder.store(id, Ordering::Release);
        if let Some(ck) = &self.checkpoints {
            ck.start(self);
        }
        Ok(conn)
    }

    /// End a turn. A write connection that was left with a transaction open is closed, which
    /// undoes the transaction, and the next writer opens a new one.
    fn give(&self, conn: Box<Sqlite>) {
        self.holder.store(0, Ordering::Release);
        if conn.c.is_autocommit() {
            *locked(&self.parked) = Some(conn);
        } else {
            *locked(&self.write_stop) = None;
            drop(conn);
        }
        if let Some(ck) = &self.checkpoints {
            if self.line.has_waiters() {
                ck.contended.store(true, Ordering::Relaxed);
            }
            ck.after_commit(&self.tuning);
        }
        self.line.leave();
    }

    /// Stop the statement the write connection is running, if `id` has the turn.
    fn interrupt(&self, id: u64) {
        if self.holder.load(Ordering::Acquire) == id {
            let stop = locked(&self.write_stop);
            if self.holder.load(Ordering::Acquire) == id
                && let Some(handle) = &*stop
            {
                handle.interrupt();
            }
        }
    }
}

impl Drop for Writers {
    fn drop(&mut self) {
        if let Some(ck) = &self.checkpoints {
            ck.stop.store(true, Ordering::Release);
            if let Some(t) = &*locked(&ck.thread) {
                t.unpark();
            }
        }
    }
}

/// `PRAGMA wal_checkpoint(<mode>)`: (blocked, pages in the log, pages copied into the database).
fn checkpoint(c: &rusqlite::Connection, mode: &str) -> Result<(bool, u32, u32), DbError> {
    let pages = |n: i64| n.clamp(0, u32::MAX as i64) as u32;
    c.query_row(&format!("PRAGMA wal_checkpoint({mode})"), [], |r| Ok((r.get::<_, i64>(0)? != 0, pages(r.get(1)?), pages(r.get(2)?)))).map_err(e)
}

impl Checkpoints {
    /// Start the checkpoint thread, at the first write.
    fn start(&self, writers: &Arc<Writers>) {
        if self.started.load(Ordering::Acquire) {
            return;
        }
        let mut thread = locked(&self.thread);
        if thread.is_some() {
            self.started.store(true, Ordering::Release);
            return;
        }
        let weak = Arc::downgrade(writers);
        match std::thread::Builder::new().name("kumi-checkpoint".into()).spawn(move || checkpoint_loop(weak)) {
            Ok(t) => {
                *thread = Some(t.thread().clone());
                self.started.store(true, Ordering::Release);
            }
            Err(e) => crate::log::error("sqlite", &format!("cannot start the checkpoint thread, so the write-ahead log is not checkpointed: {e}")),
        }
    }

    /// Pages written to the log that no checkpoint has seen.
    fn behind(&self) -> u32 {
        let (log, seen) = (self.log.load(Ordering::Relaxed), self.seen.load(Ordering::Relaxed));
        // A log shorter than it was when a checkpoint last looked has been started over since.
        if log < seen { log } else { log - seen }
    }

    /// A turn is ending: wake the checkpoint thread when the log has grown enough, and hold
    /// the next writer back for a moment when the writers are far ahead of the checkpoints.
    fn after_commit(&self, t: &Tuning) {
        let behind = self.behind();
        if behind < t.checkpoint_pages {
            return;
        }
        if !self.asked.swap(true, Ordering::AcqRel)
            && let Some(t) = &*locked(&self.thread)
        {
            t.unpark();
        }
        if self.failing.load(Ordering::Relaxed) {
            return;
        }
        let pause = if self.draining.load(Ordering::Relaxed) {
            Checkpoints::delay(behind, t.checkpoint_pages / 4).min(PACE_CATCHING_UP)
        } else {
            Checkpoints::delay(behind, t.ahead_pages)
        };
        // A sleep is never as short as asked for, so pauses are saved up and taken a few at
        // a time, and what a sleep took too long is not asked of the next writers. Only the
        // holder of the turn comes here, so nobody else changes the sum meanwhile.
        let owed = self.owed.load(Ordering::Relaxed) + pause.as_micros() as i64;
        if owed < PACE_STEP.as_micros() as i64 {
            self.owed.store(owed, Ordering::Relaxed);
            return;
        }
        let at = Instant::now();
        std::thread::sleep(Duration::from_micros(owed as u64));
        self.owed.store((owed - at.elapsed().as_micros() as i64).max(-(PACE_MAX.as_micros() as i64)), Ordering::Relaxed);
    }

    /// How long a turn is drawn out when the log holds `behind` pages that no checkpoint has
    /// seen and `limit` are allowed: nothing up to the limit, then 100 microseconds for every
    /// `limit` pages beyond it, and never more than `PACE_MAX`. Writers settle at the speed
    /// of the disk without anyone waiting long.
    fn delay(behind: u32, limit: u32) -> Duration {
        let limit = limit.max(1);
        if behind <= limit {
            return Duration::ZERO;
        }
        Duration::from_micros((behind - limit) as u64 * 100 / limit as u64).min(PACE_MAX)
    }

    /// Sync the log and copy what it holds into the database, while writers go on. Returns
    /// the length of the log.
    fn pass(&self, c: &rusqlite::Connection) -> Result<u32, DbError> {
        let (_, log, _) = checkpoint(c, "PASSIVE")?;
        self.seen.store(log, Ordering::Relaxed);
        Ok(log)
    }

    /// One round of the checkpoint thread, on its own connection `c`. `last` is when the log
    /// was last started over (or that was tried), and how long writers waited for it.
    fn round(&self, writers: &Writers, c: &rusqlite::Connection, file: &mut DatabaseFile, last: &mut Option<(Instant, Duration)>) -> Result<(), DbError> {
        let t = &writers.tuning;
        // A wake-up from before the last round has nothing left to do.
        if self.behind() < t.checkpoint_pages {
            return Ok(());
        }
        let log = self.pass(c)?;
        let contended = self.contended.swap(false, Ordering::Relaxed);
        let (since, stalled) = last.map_or((Duration::MAX, Duration::ZERO), |(at, stalled)| (at.elapsed(), stalled));
        if !t.restart_due(log, self.behind() == 0, contended, since, stalled) {
            return Ok(());
        }
        // What writers wrote since the pass above has to reach the disk while they wait.
        // Make that little first: slow them, and catch up until hardly anything is left.
        self.draining.store(true, Ordering::Relaxed);
        let done = (|| {
            for _ in 0..4 {
                if self.behind() < t.checkpoint_pages {
                    break;
                }
                self.pass(c)?;
            }
            // SQLite syncs the database only after a pass that copied the whole log, and with
            // writers at work that is the last one, for which they wait. By then the disk owes
            // everything the passes before it copied. Have it write that now, while they go on.
            file.sync(&writers.path);
            for _ in 0..2 {
                if self.behind() < t.checkpoint_pages / 4 {
                    break;
                }
                self.pass(c)?;
            }
            // SQLite can sync the database in a passive pass if no commit
            // overtakes the copy. Give it a short gap to reach that point.
            // Writers may resume during the sync itself. If they do, leave
            // the rest for a later round unless the log is already long.
            if self.behind() != 0 {
                let Some(turn) = writers.line.hold(t.wait) else { return Ok(()) };
                let Some(flush) = self.flushed.hold(Duration::ZERO) else { return Ok(()) };
                // A lone writer gets back to work sooner. With competing
                // writers, give the smaller, more frequent restarts a
                // chance to finish before adding another turn to the line.
                self.flush_wait_ms.store(if contended { 12 } else { 4 }, Ordering::Release);
                drop(turn);
                let pass = self.pass(c);
                self.flush_wait_ms.store(0, Ordering::Release);
                drop(flush);
                let pages = pass?;
                if self.behind() != 0 && pages < t.restart_max_pages {
                    *last = Some((Instant::now(), Duration::ZERO));
                    return Ok(());
                }
            }
            let Some(_turn) = writers.line.hold(t.wait) else { return Ok(()) };
            let at = Instant::now();
            let (blocked, log, _) = checkpoint(c, "RESTART")?;
            *last = Some((at, at.elapsed()));
            if blocked {
                self.seen.store(log, Ordering::Relaxed);
            } else {
                // The next commit writes the first pages of a new log.
                self.seen.store(0, Ordering::Relaxed);
                self.log.store(0, Ordering::Relaxed);
                self.restarts.fetch_add(1, Ordering::Relaxed);
            }
            Ok(())
        })();
        self.draining.store(false, Ordering::Relaxed);
        done
    }
}

/// The checkpoint thread's own descriptor of the database file, to sync it with.
///
/// Opened once and **never closed**, not even when the thread ends: closing any descriptor of a
/// file drops every lock the process has on it, those of SQLite's connections too.
#[derive(Default)]
struct DatabaseFile(Option<std::mem::ManuallyDrop<std::fs::File>>);

impl DatabaseFile {
    /// Only a head start: SQLite syncs the file itself before it relies on it, and is told of a
    /// failed write on its own descriptor. So a file that cannot be opened or synced here costs
    /// writers a longer wait and nothing else.
    fn sync(&mut self, path: &str) {
        if self.0.is_none() {
            self.0 = std::fs::File::open(path).ok().map(std::mem::ManuallyDrop::new);
        }
        if let Some(file) = &self.0 {
            let _ = file.sync_data();
        }
    }
}

fn checkpoint_loop(writers: Weak<Writers>) {
    let mut conn: Option<Sqlite> = None;
    let mut file = DatabaseFile::default();
    let mut last = None;
    let mut failed = false;
    loop {
        // Asleep until a commit asks. The flag is looked at before sleeping, because the
        // wake-up that came with it may have been used up by a wait in the writers' line.
        let writers = loop {
            let Some(writers) = writers.upgrade() else { return };
            match &writers.checkpoints {
                Some(ck) if !ck.stop.load(Ordering::Acquire) => {
                    if ck.asked.swap(false, Ordering::AcqRel) {
                        break writers;
                    }
                }
                _ => return,
            }
            drop(writers);
            std::thread::park();
        };
        let Some(ck) = &writers.checkpoints else { return };
        let done = (|| {
            if conn.is_none() {
                let c = Sqlite::open(&writers.path)?;
                // Starting the log over waits for readers that are still in it. Those are
                // gone in well under a millisecond; one that is not is not waited for.
                c.c.busy_timeout(Duration::from_millis(10)).map_err(e)?;
                conn = Some(c);
            }
            ck.round(&writers, &conn.as_ref().expect("opened above").c, &mut file, &mut last)
        })();
        ck.failing.store(done.is_err(), Ordering::Relaxed);
        match done {
            Ok(()) => failed = false,
            Err(e) => {
                conn = None;
                if !std::mem::replace(&mut failed, true) {
                    crate::log::error("sqlite", &format!("a checkpoint of the write-ahead log failed and will be tried again as the log grows: {e}"));
                }
            }
        }
    }
}

impl Sqlite {
    /// Where statements run now: on the server's write connection during a turn.
    fn conn(&self) -> &rusqlite::Connection {
        self.turn.as_ref().map_or(&self.c, |w| &w.c)
    }
    /// A trigger or conflict policy can roll back a write transaction even when the
    /// script catches the error. Refuse further statements until the turn is returned:
    /// running them now would commit writes outside the batch (or its individual retry).
    #[inline]
    fn statement_conn(&self) -> Result<&rusqlite::Connection, DbError> {
        match &self.turn {
            Some(w) if w.c.is_autocommit() => Err(DbError("write transaction was rolled back".into())),
            _ => Ok(self.conn()),
        }
    }
    /// Wait for the writers' turn. False when this connection already has it or has no
    /// writers to wait for.
    fn start_writing(&mut self) -> Result<bool, DbError> {
        self.leave_round();
        let Some(writers) = self.writers.as_ref().filter(|_| self.turn.is_none()) else { return Ok(false) };
        self.turn = Some(writers.take(self.id)?);
        Ok(true)
    }
    /// Before anything but a read. The round's transaction ends here; one in which a call has
    /// its own read transaction open becomes that call's, to commit or roll back.
    fn leave_round(&mut self) {
        if std::mem::take(&mut self.round) && !self.in_tx && !self.c.is_autocommit() && stmt(&self.c, "COMMIT").is_err() {
            let _ = stmt(&self.c, "ROLLBACK");
        }
    }
    /// End the turn. `committed` says whether what ran in it is in the database now: only
    /// then do the topics it touched become this connection's to publish.
    fn done_writing(&mut self, committed: bool) {
        let Some(conn) = self.turn.take() else { return };
        if conn.watched {
            let mut touched = locked(&conn.topics);
            if committed {
                if !touched.is_empty() {
                    self.watched = true;
                    locked(&self.topics).append(&mut touched);
                }
            } else {
                touched.clear();
            }
        }
        if let Some(writers) = &self.writers {
            writers.give(conn);
        }
    }
    /// Run one write. Outside a write transaction it waits its turn for just this statement.
    fn write<T>(&mut self, run: impl FnOnce(&rusqlite::Connection) -> rusqlite::Result<T>) -> Result<T, DbError> {
        self.leave_round();
        if self.turn.is_some() {
            return run(self.statement_conn()?).map_err(e);
        }
        if !self.c.is_autocommit() {
            // A write inside a transaction this connection opened for reading is part of that
            // transaction, so it runs here, after waiting in line like any other write.
            if !self.hooked
                && let Some(writers) = self.writers.clone()
            {
                writers.watch_on(self)?;
            }
            let _line = match &self.writers {
                Some(writers) => Some(writers.line.hold(writers.tuning.wait).ok_or_else(locked_out)?),
                None => None,
            };
            return run(&self.c).map_err(e);
        }
        let own = self.start_writing()?;
        let out = run(self.conn()).map_err(e);
        if own {
            self.done_writing(true);
        }
        out
    }
}

impl Drop for Sqlite {
    fn drop(&mut self) {
        // A turn that is still held ends here, and what was open in it is undone.
        if self.turn.as_ref().is_some_and(|turn| !turn.c.is_autocommit()) {
            let _ = stmt(self.conn(), "ROLLBACK");
        }
        self.done_writing(false);
    }
}

impl Conn for Sqlite {
    fn take_topics(&mut self) -> Vec<String> {
        if !self.watched {
            return Vec::new();
        }
        std::mem::take(&mut *locked(&self.topics)).into_iter().collect()
    }
    fn take_dirty_tables(&mut self) -> Option<Vec<String>> {
        let set = self.dirty.as_ref()?;
        Some(std::mem::take(&mut *locked(set)).into_iter().collect())
    }
    fn track(&mut self, watch: &[(&str, &[&str])]) -> Result<(), DbError> {
        self.watch(watch)
    }
    fn join_round(&mut self) {
        if self.round && self.c.is_autocommit() {
            // A statement of an earlier call failed in a way that ended the transaction.
            self.round = false;
        }
        if !self.round && !self.in_tx && !self.marked && self.turn.is_none() && self.c.is_autocommit() {
            self.round = self.begin_read().is_ok();
        }
    }
    fn end_round(&mut self) {
        self.leave_round();
    }
    fn mark(&mut self) -> bool {
        self.leave_round();
        let busy = self.marked || self.in_tx || self.watched || self.turn.is_some() || self.writers.is_some() || self.pending_writers.is_some();
        if busy || !self.c.is_autocommit() {
            return false;
        }
        self.marked = stmt(&self.c, "SAVEPOINT kumi_mark").is_ok();
        self.marked
    }
    fn back_to_mark(&mut self) -> bool {
        // Outside a transaction the mark is gone: something rolled everything back.
        if !self.marked || self.c.is_autocommit() {
            return false;
        }
        self.in_tx = false;
        stmt(&self.c, "ROLLBACK TO kumi_mark").is_ok()
    }
    fn leave_mark(&mut self) -> bool {
        if !std::mem::take(&mut self.marked) {
            return true;
        }
        self.in_tx = false;
        !self.c.is_autocommit() && stmt(&self.c, "RELEASE kumi_mark").is_ok()
    }
    fn changes(&self) -> Option<u64> {
        self.writers.is_none().then(|| self.c.total_changes())
    }
    fn begin(&mut self, write: bool) -> Result<(), DbError> {
        if self.marked {
            if self.in_tx {
                return Err(DbError("cannot start a transaction within a transaction".into()));
            }
            stmt(&self.c, "SAVEPOINT kumi_tx")?;
            self.in_tx = true;
            return Ok(());
        }
        if !write {
            if let Some((calls, _)) = &mut self.unmapped {
                *calls += 1;
            }
            if self.round {
                if self.in_tx {
                    return Err(DbError("cannot start a transaction within a transaction".into()));
                }
                self.in_tx = true;
                return Ok(());
            }
            let out = self.begin_read();
            if out.is_ok() {
                self.in_tx = true;
            }
            return out;
        }
        let own = self.start_writing()?;
        let out = stmt(self.conn(), "BEGIN IMMEDIATE");
        if out.is_ok() {
            if self.turn.is_none() {
                self.in_tx = true;
            }
        } else if own {
            self.done_writing(false);
        }
        out
    }
    fn commit(&mut self) -> Result<(), DbError> {
        if self.marked {
            if !std::mem::take(&mut self.in_tx) {
                return Err(DbError("cannot commit - no transaction is active".into()));
            }
            return stmt(&self.c, "RELEASE kumi_tx");
        }
        if self.round && self.turn.is_none() {
            // It only read, and the round goes on for the calls after it.
            if !std::mem::take(&mut self.in_tx) {
                return Err(DbError("cannot commit - no transaction is active".into()));
            }
            return Ok(());
        }
        let out = stmt(self.conn(), "COMMIT");
        // A commit that failed and left its transaction open keeps the turn until the rollback.
        if out.is_ok() || self.conn().is_autocommit() {
            let wrote = self.turn.is_some();
            if !wrote {
                self.in_tx = false;
            }
            if let (Some(_), Some(writers)) = (&self.turn, &self.writers) {
                writers.line.wake_next();
            }
            self.done_writing(out.is_ok());
        }
        out
    }
    fn rollback(&mut self) -> Result<(), DbError> {
        if !self.in_tx && self.turn.is_none() {
            return Ok(());
        }
        if self.marked {
            self.in_tx = false;
            return if self.c.is_autocommit() { Ok(()) } else { stmt(&self.c, "ROLLBACK TO kumi_tx").and_then(|()| stmt(&self.c, "RELEASE kumi_tx")) };
        }
        if self.round && self.turn.is_none() {
            // Nothing was written in it. A statement that failed may have ended the transaction.
            self.in_tx = false;
            self.round = !self.c.is_autocommit();
            return Ok(());
        }
        // Only what is undone here is forgotten. With a transaction open on this connection
        // itself, its writes are in `topics`; with nothing open, what is there was committed
        // (the worker rolls back after every job, also one that committed) and is still to
        // be published. A turn's own writes are dropped by `done_writing(false)` below.
        if self.watched && !self.c.is_autocommit() {
            locked(&self.topics).clear();
        }
        let mut out = Ok(());
        if self.turn.is_some() {
            if !self.conn().is_autocommit() {
                out = stmt(self.conn(), "ROLLBACK");
            }
            self.done_writing(false);
        }
        if self.in_tx {
            if !self.c.is_autocommit() {
                out = out.and(stmt(&self.c, "ROLLBACK"));
            }
            self.in_tx = false;
        }
        out
    }
    fn exec(&mut self, sql: &str, args: &[Val]) -> Result<u64, DbError> {
        self.write(|c| c.prepare_cached(sql)?.execute(rusqlite::params_from_iter(args)).map(|n| n as u64))
    }
    fn insert(&mut self, sql: &str, args: &[Val]) -> Result<i64, DbError> {
        self.write(|c| {
            let mut st = c.prepare_cached(sql)?;
            if st.column_count() > 0 {
                // `INSERT ... RETURNING id`: the id is the first column of the row it returns.
                return st.query_row(rusqlite::params_from_iter(args), |r| r.get(0));
            }
            st.insert(rusqlite::params_from_iter(args))
        })
    }
    fn query(&mut self, sql: &str, args: &[Val]) -> Result<Vec<Vec<Val>>, DbError> {
        let mut st = self.statement_conn()?.prepare_cached(sql).map_err(e)?;
        let n = st.column_count();
        let mut rows = st.query(rusqlite::params_from_iter(args)).map_err(e)?;
        let mut out = Vec::new();
        while let Some(r) = rows.next().map_err(e)? {
            let mut v = Vec::with_capacity(n);
            for i in 0..n {
                v.push(match r.get_ref(i).map_err(e)? {
                    ValueRef::Null => Val::Null,
                    ValueRef::Integer(x) => Val::Int(x),
                    // Not repaired: a script would store the repair over the original.
                    ValueRef::Text(t) => Val::Text(
                        std::str::from_utf8(t)
                            .map_err(|_| DbError("a text value in the result is not valid UTF-8, so it was not read (it would come back altered). The database holds bytes some other program stored; repair them there".into()))?
                            .to_string(),
                    ),
                    ValueRef::Real(f) => Val::Float(f),
                    ValueRef::Blob(_) => return Err(DbError("blob columns are not supported".into())),
                });
            }
            out.push(v);
        }
        Ok(out)
    }
    fn batch(&mut self, sql: &str) -> Result<(), DbError> {
        self.write(|c| c.execute_batch(sql))
    }
    fn interrupter(&self) -> Option<Box<dyn Fn() + Send + Sync>> {
        let (own, writers, id) = (self.c.get_interrupt_handle(), self.writers.clone(), self.id);
        Some(Box::new(move || {
            own.interrupt();
            // Its write transaction runs on the server's write connection: that is stopped
            // too, but only while the turn is this connection's.
            if let Some(writers) = &writers {
                writers.interrupt(id);
            }
        }))
    }
    fn writers_waiting(&self) -> bool {
        self.writers.as_ref().is_some_and(|w| w.line.has_waiters())
    }
    fn activate_for_server(&mut self) -> Result<(), DbError> {
        if let Some(writers) = self.pending_writers.take() {
            self.tune_reader()?;
            self.writers = Some(writers);
        }
        Ok(())
    }
    fn exec_args(&mut self, sql: &str, args: &[Arg<'_>]) -> Result<u64, DbError> {
        self.write(|c| c.prepare_cached(sql)?.execute(rusqlite::params_from_iter(args)).map(|n| n as u64))
    }
    fn insert_args(&mut self, sql: &str, args: &[Arg<'_>]) -> Result<i64, DbError> {
        self.write(|c| {
            let mut st = c.prepare_cached(sql)?;
            if st.column_count() > 0 {
                return st.query_row(rusqlite::params_from_iter(args), |r| r.get(0));
            }
            st.insert(rusqlite::params_from_iter(args))
        })
    }
    fn query_each(
        &mut self,
        sql: &str,
        args: &[Arg<'_>],
        query: &'static str,
        cols: &'static [&'static str],
        f: &mut dyn FnMut(&mut RowRef<'_>) -> Result<(), DbError>,
    ) -> Result<(), DbError> {
        let mut st = self.statement_conn()?.prepare_cached(sql).map_err(e)?;
        let n = st.column_count();
        for (i, a) in args.iter().enumerate() {
            match a {
                Arg::Null => st.raw_bind_parameter(i + 1, rusqlite::types::Null).map_err(e)?,
                Arg::Int(v) => st.raw_bind_parameter(i + 1, *v).map_err(e)?,
                Arg::Float(v) => st.raw_bind_parameter(i + 1, *v).map_err(e)?,
                Arg::Text(v) => st.raw_bind_parameter(i + 1, *v).map_err(e)?,
                Arg::Owned(v) => st.raw_bind_parameter(i + 1, v.as_str()).map_err(e)?,
            }
        }
        let mut rows = st.raw_query();
        while let Some(r) = rows.next().map_err(e)? {
            let mut row = RowRef::sqlite(r, n, query, cols);
            f(&mut row)?;
        }
        Ok(())
    }
    fn query_one(
        &mut self,
        sql: &str,
        args: &[Arg<'_>],
        query: &'static str,
        cols: &'static [&'static str],
        f: &mut dyn FnMut(&mut RowRef<'_>) -> Result<(), DbError>,
    ) -> Result<bool, DbError> {
        let mut st = self.statement_conn()?.prepare_cached(sql).map_err(e)?;
        let n = st.column_count();
        for (i, a) in args.iter().enumerate() {
            match a {
                Arg::Null => st.raw_bind_parameter(i + 1, rusqlite::types::Null).map_err(e)?,
                Arg::Int(v) => st.raw_bind_parameter(i + 1, *v).map_err(e)?,
                Arg::Float(v) => st.raw_bind_parameter(i + 1, *v).map_err(e)?,
                Arg::Text(v) => st.raw_bind_parameter(i + 1, *v).map_err(e)?,
                Arg::Owned(v) => st.raw_bind_parameter(i + 1, v.as_str()).map_err(e)?,
            }
        }
        let mut rows = st.raw_query();
        if let Some(r) = rows.next().map_err(e)? {
            let mut row = RowRef::sqlite(r, n, query, cols);
            f(&mut row)?;
            Ok(true)
        } else {
            Ok(false)
        }
    }
}

/// A SQLite database file.
pub struct SqliteBackend {
    path: String,
    writers: Arc<Writers>,
}

impl SqliteBackend {
    /// `watch` lists each table some live page reads and the columns pages key on.
    pub fn new(path: &str, watch: &[(&str, &[&str])]) -> SqliteBackend {
        // `KUMI_SQLITE_CHECKPOINT=inline` leaves checkpoints to SQLite, inside commits.
        SqliteBackend::tuned(path, watch, TUNING, std::env::var("KUMI_SQLITE_CHECKPOINT").is_ok_and(|v| v == "inline"))
    }

    fn tuned(path: &str, watch: &[(&str, &[&str])], tuning: Tuning, inline: bool) -> SqliteBackend {
        let watch: Vec<(String, Vec<String>)> = watch.iter().map(|(t, c)| (t.to_string(), c.iter().map(|x| x.to_string()).collect())).collect();
        SqliteBackend { path: path.to_string(), writers: Arc::new(Writers::new(path, &watch, tuning, inline)) }
    }
}

impl Backend for SqliteBackend {
    fn watch_response_cache(&self) {
        let writers = Arc::downgrade(&self.writers);
        crate::cache::watch_sqlite(move || writers.upgrade()?.data_version());
    }
    fn dialect(&self) -> Dialect {
        Dialect::Sqlite
    }
    fn connect_for_setup(&self) -> Result<Box<dyn Conn>, DbError> {
        let mut c = Sqlite::open(&self.path)?;
        c.pending_writers = Some(self.writers.clone());
        Ok(Box::new(c))
    }
    fn connect(&self) -> Result<Box<dyn Conn>, DbError> {
        let mut c = Sqlite::open(&self.path)?;
        c.tune_reader()?;
        c.writers = Some(self.writers.clone());
        Ok(Box::new(c))
    }
    fn bind_live_open(&self, live: Arc<AtomicUsize>) {
        let _ = self.writers.live_open.set(live);
    }
}

#[cfg(test)]
mod generated_column_tests {
    use super::*;

    /// A generated column in front of the watched one must not shift which value a key topic carries.
    #[test]
    fn key_topics_come_from_the_watched_column_past_a_generated_one() {
        for kind in ["VIRTUAL", "STORED"] {
            let mut c = Sqlite::memory();
            c.batch(&format!("CREATE TABLE t (id INTEGER PRIMARY KEY, twice INTEGER GENERATED ALWAYS AS (id * 2) {kind}, owner INTEGER NOT NULL)")).unwrap();
            c.watch(&[("t", &["owner"])]).unwrap();
            c.exec("INSERT INTO t (id, owner) VALUES (21, 7)", &[]).unwrap();
            assert_eq!(c.take_topics(), ["t", "t.owner=7"], "{kind}");
            c.exec("UPDATE t SET owner = 8 WHERE id = 21", &[]).unwrap();
            assert_eq!(c.take_topics(), ["t", "t.owner=7", "t.owner=8"], "{kind}");
        }
    }
}

/// What the writers of one server guarantee: one connection for all write transactions, turns
/// in arrival order, checkpoints behind them.
#[cfg(test)]
mod writers_tests {
    use super::*;
    use crate::run::{Effects, Env, NOT_WAITING, finish};
    use std::panic::{AssertUnwindSafe, catch_unwind};

    const QUICK: Tuning = Tuning {
        wait: Duration::from_secs(30),
        checkpoint_pages: 8,
        restart_pages: 24,
        restart_every: Duration::ZERO,
        restart_max_pages: 1000,
        ahead_pages: 400,
    };

    /// A database file of this test's own, with one table, and the backend of a server on it.
    struct Db {
        dir: std::path::PathBuf,
        backend: SqliteBackend,
    }

    impl Drop for Db {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    impl Db {
        fn new(name: &str, watch: &[(&str, &[&str])], tuning: Tuning, inline: bool) -> Db {
            let dir = std::env::temp_dir().join(format!("kumi-writers-{}-{name}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            let path = dir.join("app.db");
            let backend = SqliteBackend::tuned(path.to_str().unwrap(), watch, tuning, inline);
            let mut setup = backend.connect_for_setup().unwrap();
            setup.batch("CREATE TABLE t (id INTEGER PRIMARY KEY, owner INTEGER NOT NULL, body TEXT NOT NULL)").unwrap();
            setup.batch(&crate::sysschema::system_schema(Dialect::Sqlite)).unwrap();
            Db { dir, backend }
        }
        fn conn(&self) -> Box<dyn Conn> {
            self.backend.connect().unwrap()
        }
        fn waiting(&self) -> usize {
            self.backend.writers.line.waiting()
        }
        fn restarts(&self) -> u32 {
            self.backend.writers.checkpoints.as_ref().map_or(0, |ck| ck.restarts.load(Ordering::Relaxed))
        }
        fn log_bytes(&self) -> u64 {
            std::fs::metadata(self.dir.join("app.db-wal")).map_or(0, |m| m.len())
        }
    }

    fn add(c: &mut dyn Conn, owner: i64, body: &str) -> Result<u64, DbError> {
        c.exec("INSERT INTO t (owner, body) VALUES (?1, ?2)", &[Val::Int(owner), body.into()])
    }

    fn int(c: &mut dyn Conn, sql: &str) -> i64 {
        match c.query(sql, &[]).unwrap().first().and_then(|r| r.first()) {
            Some(Val::Int(n)) => *n,
            other => panic!("{sql}: {other:?}"),
        }
    }

    fn eventually(what: &str, mut check: impl FnMut() -> bool) {
        let until = Instant::now() + Duration::from_secs(30);
        while !check() {
            assert!(Instant::now() < until, "never happened: {what}");
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    #[test]
    fn only_the_write_connection_has_the_larger_page_cache() {
        let db = Db::new("page-caches", &[], QUICK, false);
        let mut c = db.conn();
        let cache = "PRAGMA cache_size";
        assert_eq!(int(&mut *c, cache), -500, "a reader");
        c.begin(true).unwrap();
        assert_eq!(int(&mut *c, cache), -2000, "a write transaction runs on the write connection");
        c.commit().unwrap();
        assert_eq!(int(&mut *c, cache), -500, "the same reader after its turn");
        let mut setup = db.backend.connect_for_setup().unwrap();
        setup.activate_for_server().unwrap();
        assert_eq!(int(&mut *setup, cache), -500, "the setup connection, once it serves");
    }

    #[test]
    fn a_reader_of_a_large_file_maps_it_once_it_is_busy() {
        const SETTINGS: [&str; 2] = ["PRAGMA main.mmap_size", "PRAGMA cache_size"];
        fn call(c: &mut dyn Conn) {
            c.begin(false).unwrap();
            assert_eq!(int(c, "SELECT count(*) FROM t WHERE length(body) = 3000"), 3000);
            c.commit().unwrap();
        }
        let settings = |c: &mut dyn Conn| SETTINGS.map(|sql| int(c, sql));
        let db = Db::new("mapped-when-busy", &[], TUNING, true);
        assert_eq!(settings(&mut *db.conn()), [0, -500], "a small file");
        let fill = "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 3000) INSERT INTO t (owner, body) SELECT i, printf('%.3000c', 'x') FROM n";
        db.conn().exec(fill, &[]).unwrap();
        db.conn().query("PRAGMA wal_checkpoint(TRUNCATE)", &[]).unwrap();
        // What a mapped reader answers here: nothing is mapped where SQLite cannot.
        let mapped = {
            let mut c = db.backend.connect_for_setup().unwrap();
            c.batch(MAPPED).unwrap();
            settings(&mut *c)
        };

        let mut c = Sqlite::open(&db.backend.path).unwrap();
        c.tune_reader().unwrap();
        // As many calls as it takes, but over a longer time.
        for _ in 1..BUSY_CALLS {
            call(&mut c);
        }
        assert_eq!(settings(&mut c), [0, -16], "one call short of busy");
        c.unmapped.as_mut().unwrap().1 = Instant::now().checked_sub(BUSY_WITHIN).unwrap();
        call(&mut c);
        assert_eq!(settings(&mut c), [0, -16], "now and then a call");
        assert_eq!(c.unmapped.unwrap().0, 0, "counted anew");
        // The calls of a round count one by one, and the file is mapped between two rounds.
        c.unmapped = Some((0, Instant::now()));
        c.join_round();
        for _ in 0..BUSY_CALLS {
            call(&mut c);
        }
        assert_eq!(settings(&mut c), [0, -16]);
        c.end_round();
        c.unmapped.as_mut().unwrap().1 = Instant::now();
        c.join_round();
        call(&mut c);
        assert_eq!(settings(&mut c), mapped);
        c.end_round();
        call(&mut c);
        assert!(c.unmapped.is_none());
    }

    /// Closing it would drop the locks of every connection this process has to the file.
    #[test]
    #[cfg(target_os = "linux")]
    fn the_checkpoint_threads_descriptor_of_the_database_is_one_and_never_closed() {
        let db = Db::new("kept-descriptor", &[], QUICK, false);
        let path = db.dir.canonicalize().unwrap().join("synced");
        let open = || std::fs::read_dir("/proc/self/fd").unwrap().flatten().filter(|fd| std::fs::read_link(fd.path()).is_ok_and(|to| to == path)).count();
        {
            let mut file = DatabaseFile::default();
            file.sync(path.to_str().unwrap());
            assert_eq!(open(), 0, "a file that is not there is not made");
            assert!(!path.exists());
            std::fs::write(&path, "a page").unwrap();
            for _ in 0..3 {
                file.sync(path.to_str().unwrap());
                assert_eq!(open(), 1);
            }
        }
        assert_eq!(open(), 1, "the thread has ended, the process has not");
    }

    #[test]
    fn a_local_commit_cannot_hide_a_previous_external_commit() {
        let db = Db::new("data-version", &[], QUICK, false);
        let writers = &db.backend.writers;
        let mut local = db.conn();
        let initial = writers.data_version().unwrap();
        local.begin(true).unwrap();
        assert_eq!(writers.data_version(), None);
        add(&mut *local, 0, "local").unwrap();
        local.commit().unwrap();
        assert_eq!(writers.data_version(), Some(initial));
        let mut external = Sqlite::open(db.dir.join("app.db").to_str().unwrap()).unwrap();
        add(&mut external, 1, "external").unwrap();
        local.begin(true).unwrap();
        add(&mut *local, 2, "local").unwrap();
        local.commit().unwrap();
        assert_ne!(writers.data_version().unwrap(), initial);
    }

    #[test]
    fn a_caught_rollback_cannot_write_outside_a_batch_or_its_individual_retry() {
        let db = Db::new("batch-rollback", &[], QUICK, false);
        let mut c = db.conn();
        for mode in [Some(true), Some(false), None] {
            c.begin(true).unwrap();
            add(&mut *c, 1, "first").unwrap();
            let mut batch;
            let call: &mut dyn Conn = if let Some(optimistic) = mode {
                batch = crate::server::BatchWriteConn::new(&mut *c, optimistic);
                batch.begin(true).unwrap();
                &mut batch
            } else {
                &mut *c
            };
            assert!(call.exec("INSERT OR ROLLBACK INTO t VALUES (1, 1, 'conflict')", &[]).is_err());
            assert!(add(call, 2, "caught").is_err());
            assert!(call.query("INSERT INTO t (owner,body) VALUES (3,'caught') RETURNING id", &[]).is_err());
            assert!(c.commit().is_err());
            c.rollback().unwrap();
            assert_eq!(int(&mut *c, "SELECT COUNT(*) FROM t"), 0);
        }
    }

    #[test]
    fn write_transactions_take_turns_in_arrival_order() {
        let db = Db::new("order", &[], QUICK, false);
        let mut first = db.conn();
        first.begin(true).unwrap();
        add(&mut *first, 0, "first").unwrap();
        std::thread::scope(|s| {
            for i in 0..6 {
                let mut c = db.conn();
                s.spawn(move || {
                    c.begin(true).unwrap();
                    // A transaction reads on the connection it writes on: it sees every turn before its own.
                    assert_eq!(int(&mut *c, "SELECT COUNT(*) FROM t"), i + 1);
                    add(&mut *c, i, "later").unwrap();
                    c.commit().unwrap();
                });
                while db.waiting() <= i as usize {
                    std::thread::yield_now();
                }
            }
            first.commit().unwrap();
        });
        let rows = first.query("SELECT owner FROM t WHERE body = 'later' ORDER BY id", &[]).unwrap();
        assert_eq!(rows, (0..6).map(|i| vec![Val::Int(i)]).collect::<Vec<_>>());
        assert_eq!(db.waiting(), 0);
    }

    #[test]
    fn a_write_is_seen_by_its_own_transaction_at_once_and_by_others_after_the_commit_and_reads_never_wait() {
        let db = Db::new("isolation", &[], QUICK, false);
        let (mut writer, mut reader) = (db.conn(), db.conn());
        writer.begin(true).unwrap();
        assert_eq!(writer.insert("INSERT INTO t (owner, body) VALUES (1, 'a')", &[]), Ok(1));
        assert_eq!(int(&mut *writer, "SELECT COUNT(*) FROM t"), 1);
        // The writer keeps its turn for as long as its script takes. Reads go on meanwhile,
        // in and out of transactions, and see the database as it was committed.
        assert_eq!(int(&mut *reader, "SELECT COUNT(*) FROM t"), 0);
        reader.begin(false).unwrap();
        assert_eq!(int(&mut *reader, "SELECT COUNT(*) FROM t"), 0);
        reader.commit().unwrap();
        writer.commit().unwrap();
        assert_eq!(int(&mut *reader, "SELECT COUNT(*) FROM t"), 1);
        // Outside a transaction a write waits its turn for one statement, and a read after it sees it.
        assert_eq!(add(&mut *reader, 2, "b"), Ok(1));
        assert_eq!(int(&mut *reader, "SELECT COUNT(*) FROM t"), 2);
        assert_eq!(int(&mut *writer, "SELECT COUNT(*) FROM t"), 2);
    }

    #[test]
    fn topics_are_those_of_committed_work_and_go_to_the_connection_that_committed() {
        let db = Db::new("topics", &[("t", &["owner"])], QUICK, false);
        let (mut a, mut b) = (db.conn(), db.conn());
        // Rolled back: nothing to publish, now or by whoever writes next on the same connection.
        a.begin(true).unwrap();
        add(&mut *a, 7, "undone").unwrap();
        a.rollback().unwrap();
        assert!(a.take_topics().is_empty());
        b.begin(true).unwrap();
        add(&mut *b, 8, "kept").unwrap();
        assert!(b.take_topics().is_empty(), "nothing is published before the commit");
        b.commit().unwrap();
        assert_eq!(b.take_topics(), ["t", "t.owner=8"]);
        assert!(a.take_topics().is_empty());
        // A commit that fails publishes nothing either.
        let mut setup = db.backend.connect_for_setup().unwrap();
        setup.batch("CREATE TABLE child (id INTEGER PRIMARY KEY, t_id INTEGER NOT NULL REFERENCES t (id) DEFERRABLE INITIALLY DEFERRED)").unwrap();
        a.begin(true).unwrap();
        add(&mut *a, 9, "with a child that points nowhere").unwrap();
        a.exec("INSERT INTO child (t_id) VALUES (999)", &[]).unwrap();
        assert!(a.commit().is_err());
        a.rollback().unwrap();
        assert!(a.take_topics().is_empty());
        assert_eq!(int(&mut *b, "SELECT COUNT(*) FROM t"), 1);
        // A single statement is its own transaction.
        add(&mut *a, 10, "alone").unwrap();
        assert_eq!(a.take_topics(), ["t", "t.owner=10"]);
        assert!(b.take_topics().is_empty());
    }

    #[test]
    fn a_call_that_panics_or_is_dropped_mid_transaction_commits_nothing_and_frees_the_turn() {
        let db = Db::new("panic", &[("t", &[])], QUICK, false);
        let mut other = db.conn();
        // What the server does with a script that panics: unwind, then roll back.
        let mut c = db.conn();
        let ran = catch_unwind(AssertUnwindSafe(|| {
            c.begin(true).unwrap();
            add(&mut *c, 1, "from a script that panics").unwrap();
            panic!("the script panicked");
        }));
        assert!(ran.is_err());
        c.rollback().unwrap();
        assert!(c.take_topics().is_empty());
        // A connection that is dropped with its transaction open (an abandoned call's, when
        // its script returns at last) undoes it too.
        let mut gone = db.conn();
        gone.begin(true).unwrap();
        add(&mut *gone, 2, "from a call that was abandoned").unwrap();
        drop(gone);
        // The next writers get their turn at once, on a connection with nothing left open.
        other.begin(true).unwrap();
        assert_eq!(int(&mut *other, "SELECT COUNT(*) FROM t"), 0);
        add(&mut *other, 3, "kept").unwrap();
        other.commit().unwrap();
        assert_eq!(other.take_topics(), ["t"]);
        c.begin(true).unwrap();
        c.commit().unwrap();
        assert_eq!(int(&mut *c, "SELECT COUNT(*) FROM t"), 1);
        assert_eq!(db.waiting(), 0);
    }

    #[test]
    fn a_writer_that_waits_too_long_is_told_so_and_has_written_nothing() {
        let db = Db::new("timeout", &[], Tuning { wait: Duration::from_millis(40), ..QUICK }, false);
        let (mut slow, mut late) = (db.conn(), db.conn());
        slow.begin(true).unwrap();
        add(&mut *slow, 1, "slow").unwrap();
        assert!(late.begin(true).unwrap_err().0.contains("database is locked"));
        assert!(add(&mut *late, 2, "late").unwrap_err().0.contains("database is locked"));
        // Reading is not writing.
        assert_eq!(int(&mut *late, "SELECT COUNT(*) FROM t"), 0);
        slow.commit().unwrap();
        late.begin(true).unwrap();
        add(&mut *late, 3, "in time").unwrap();
        late.commit().unwrap();
        assert_eq!(late.query("SELECT body FROM t ORDER BY id", &[]).unwrap(), vec![vec![Val::Text("slow".into())], vec![Val::Text("in time".into())]]);
    }

    #[test]
    fn a_jobs_work_and_its_completion_are_one_transaction() {
        let db = Db::new("job", &[], QUICK, false);
        let mut c = db.conn();
        let id = c.insert("INSERT INTO kumi_jobs (script, payload, run_at_ms) VALUES ('a/job', '{}', 0)", &[]).unwrap();
        c.begin(true).unwrap();
        add(&mut *c, 1, "the job's work").unwrap();
        finish(
            &mut Env { conn: &mut *c, now_ms: 9, seed: 1, job: Some(id), body: &[], meta: None, cookies: &[], api_key: None, auth_refused: None },
            &Effects::default(),
        )
        .unwrap();
        let mut other = db.conn();
        assert_eq!(other.query("SELECT (SELECT COUNT(*) FROM t), done_ms FROM kumi_jobs", &[]).unwrap(), vec![vec![Val::Int(1), Val::Int(9)]]);
        // A second run of a job that is done cannot finish, and nothing it did remains.
        c.begin(true).unwrap();
        add(&mut *c, 2, "a second run").unwrap();
        let e = finish(
            &mut Env { conn: &mut *c, now_ms: 10, seed: 2, job: Some(id), body: &[], meta: None, cookies: &[], api_key: None, auth_refused: None },
            &Effects::default(),
        )
        .unwrap_err();
        assert!(e.0.starts_with(NOT_WAITING), "{e}");
        c.rollback().unwrap();
        assert_eq!(int(&mut *other, "SELECT COUNT(*) FROM t"), 1);
        // The turn is free again.
        other.begin(true).unwrap();
        other.commit().unwrap();
    }

    #[test]
    fn stopping_a_connection_stops_its_statement_on_the_write_connection_and_nobody_elses() {
        let db = Db::new("interrupt", &[], QUICK, false);
        let (mut busy, bystander) = (db.conn(), db.conn());
        let (stop_busy, stop_bystander) = (busy.interrupter().unwrap(), bystander.interrupter().unwrap());
        busy.begin(true).unwrap();
        add(&mut *busy, 1, "before").unwrap();
        let started = Instant::now();
        let ran = std::thread::scope(|s| {
            s.spawn(|| {
                std::thread::sleep(Duration::from_millis(60));
                stop_bystander();
                std::thread::sleep(Duration::from_millis(140));
                stop_busy();
            });
            busy.query("WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 2000000000) SELECT COUNT(*) FROM n", &[])
        });
        assert!(ran.unwrap_err().0.contains("interrupt"));
        assert!(started.elapsed() >= Duration::from_millis(200), "stopped by a connection that did not have the turn");
        busy.rollback().unwrap();
        // Stopping a connection that runs nothing does no harm to whoever writes next.
        stop_busy();
        let mut next = db.conn();
        next.begin(true).unwrap();
        add(&mut *next, 2, "after").unwrap();
        next.commit().unwrap();
        assert_eq!(int(&mut *next, "SELECT COUNT(*) FROM t"), 1);
    }

    #[test]
    fn restarts_prefer_a_gap_and_limit_the_backlog_when_writers_compete() {
        let t = TUNING;
        let slow = Duration::from_millis(40);
        let soon = t.restart_every;
        let later = slow * 100;
        assert!(!t.restart_due(t.restart_pages - 1, true, true, later, slow));
        assert!(!t.restart_due(t.restart_pages, true, false, soon, slow));
        assert!(t.restart_due(t.restart_pages, true, false, later, slow));
        let busy = t.restart_max_pages / 4;
        assert!(!t.restart_due(busy - 1, false, true, later, slow));
        assert!(!t.restart_due(busy, false, false, soon, slow));
        assert!(t.restart_due(busy, false, false, later, slow));
        assert!(t.restart_due(busy, false, true, soon, slow));
        assert!(t.restart_due(t.restart_max_pages, false, false, soon, slow));
        assert!(!t.restart_due(t.restart_max_pages, false, true, Duration::ZERO, slow));
    }

    #[test]
    fn the_log_is_checkpointed_behind_the_writers_and_started_over() {
        let db = Db::new("checkpoint", &[], QUICK, false);
        let ck = db.backend.writers.checkpoints.as_ref().unwrap();
        let mut c = db.conn();
        let mut written = 0;
        let text = "x".repeat(3000);
        // Every row takes most of a page, so the log grows by a page or more per commit, and
        // only starting it over makes it short again. Who starts it over depends on the disk:
        // where a checkpoint is done before the next commit, SQLite does at that commit; where
        // commits come while a checkpoint syncs, the log outgrows `restart_pages` and the
        // checkpoint thread does, in a writer's turn. Both are counted.
        eventually("the log was started over three times and is short again", || {
            c.begin(true).unwrap();
            add(&mut *c, written, &text).unwrap();
            c.commit().unwrap();
            written += 1;
            db.restarts() >= 3 && written > 2 * QUICK.restart_pages as i64 && ck.log.load(Ordering::Relaxed) < QUICK.restart_pages
        });
        assert!(written > QUICK.restart_pages as i64, "{written} rows cannot have filled three logs");
        assert_eq!(int(&mut *c, "SELECT COUNT(*) FROM t"), written);
        assert_eq!(c.query("PRAGMA integrity_check", &[]).unwrap(), vec![vec![Val::Text("ok".into())]]);
        // What a checkpoint copied is in the database file itself: the file alone, without
        // its log, already holds the rows of the logs that were started over.
        let alone = db.dir.join("copy.db");
        std::fs::copy(db.dir.join("app.db"), &alone).unwrap();
        let mut copy = Sqlite::open(alone.to_str().unwrap()).unwrap();
        assert!(int(&mut copy, "SELECT COUNT(*) FROM t") >= 20);
        assert!(db.log_bytes() > 0);
    }

    /// What a checkpoint's sync means is the system's. On Apple's systems a plain `fsync`
    /// leaves the data in the drive's cache, so every connection asks SQLite for the full one
    /// at checkpoints; elsewhere the setting stays as SQLite has it.
    #[test]
    fn a_checkpoint_syncs_to_the_disk_on_every_system() {
        let db = Db::new("fullsync", &[], QUICK, false);
        let mut c = db.conn();
        add(&mut *c, 0, "x").unwrap();
        let want = if cfg!(target_vendor = "apple") { 1 } else { 0 };
        assert_eq!(int(&mut *c, "PRAGMA checkpoint_fullfsync"), want);
        // The connection writes run on, and the one that set the database up, say the same.
        assert_eq!(int(&mut *db.backend.connect_for_setup().unwrap(), "PRAGMA checkpoint_fullfsync"), want);
        let direct = Sqlite::open(db.dir.join("app.db").to_str().unwrap()).unwrap();
        assert_eq!(direct.c.query_row("PRAGMA checkpoint_fullfsync", [], |r| r.get::<_, i64>(0)).unwrap(), want);
        // Commits themselves sync nothing, on any system: that is what `synchronous=NORMAL` is.
        assert_eq!(direct.c.query_row("PRAGMA synchronous", [], |r| r.get::<_, i64>(0)).unwrap(), 1);
        assert_eq!(direct.c.query_row("PRAGMA fullfsync", [], |r| r.get::<_, i64>(0)).unwrap(), 0);
    }

    #[test]
    fn a_reader_that_stays_does_not_stop_writers_and_the_log_starts_over_once_it_is_gone() {
        let db = Db::new("reader", &[], QUICK, false);
        let (mut c, mut reader) = (db.conn(), db.conn());
        add(&mut *c, 0, "seen by the reader").unwrap();
        reader.begin(false).unwrap();
        assert_eq!(int(&mut *reader, "SELECT COUNT(*) FROM t"), 1);
        let text = "x".repeat(3000);
        for i in 0..200 {
            c.begin(true).unwrap();
            add(&mut *c, i, &text).unwrap();
            c.commit().unwrap();
        }
        // The reader still sees its own moment, so the log could not be started over.
        assert_eq!(int(&mut *reader, "SELECT COUNT(*) FROM t"), 1);
        assert_eq!(db.restarts(), 0);
        reader.commit().unwrap();
        eventually("the log was started over after the reader left", || {
            c.begin(true).unwrap();
            add(&mut *c, 0, &text).unwrap();
            c.commit().unwrap();
            db.restarts() >= 1
        });
        assert_eq!(int(&mut *reader, "SELECT COUNT(*) FROM t"), int(&mut *c, "SELECT COUNT(*) FROM t"));
    }

    #[test]
    fn reads_of_one_round_see_one_moment_and_the_next_round_sees_what_was_committed_meanwhile() {
        const COUNT: &str = "SELECT COUNT(*) FROM t";
        let db = Db::new("round", &[], QUICK, false);
        let (mut c, mut other) = (db.conn(), db.conn());
        for round in 0..3 {
            c.join_round();
            // A call with a transaction, one without, one that gives up, each after a commit.
            c.begin(false).unwrap();
            assert_eq!(int(&mut *c, COUNT), round * 3);
            assert_eq!(c.begin(false), Err(DbError("cannot start a transaction within a transaction".into())));
            c.commit().unwrap();
            assert_eq!(c.commit(), Err(DbError("cannot commit - no transaction is active".into())));
            for k in 0..3 {
                add(&mut *other, k, "a").unwrap();
                c.rollback().unwrap();
                c.join_round();
                c.begin(false).unwrap();
                assert_eq!(int(&mut *c, COUNT), round * 3);
                if k == 0 {
                    c.commit().unwrap()
                } else {
                    c.rollback().unwrap()
                }
                assert_eq!(int(&mut *c, COUNT), round * 3);
            }
            c.end_round();
            assert_eq!(int(&mut *c, COUNT), round * 3 + 3);
            c.end_round();
        }
        // Between rounds nothing is held: a read sees the last commit.
        add(&mut *other, 9, "b").unwrap();
        assert_eq!(int(&mut *c, COUNT), 10);
    }

    #[test]
    fn a_write_ends_the_round_and_a_transaction_that_is_open_in_it_stays_the_calls_own() {
        const COUNT: &str = "SELECT COUNT(*) FROM t";
        let db = Db::new("round-writes", &[("t", &[])], QUICK, false);
        let (mut c, mut other) = (db.conn(), db.conn());
        let mut n = 0;
        // One statement, then a transaction: each sees what others committed since the round began.
        for transaction in [false, true] {
            c.join_round();
            assert_eq!(int(&mut *c, COUNT), n);
            add(&mut *other, 1, "elsewhere").unwrap();
            assert_eq!(int(&mut *c, COUNT), n);
            if transaction {
                c.begin(true).unwrap();
                assert_eq!(int(&mut *c, COUNT), n + 1);
            }
            add(&mut *c, 1, "here").unwrap();
            assert_eq!(int(&mut *c, COUNT), n + 2);
            if transaction {
                c.commit().unwrap();
            }
            assert_eq!(c.take_topics(), ["t"]);
            n += 2;
            assert_eq!(int(&mut *other, COUNT), n);
        }
        // A read transaction that turns out to write keeps its moment and its rows, and what it
        // wrote is undone or kept with it.
        for (joins, keep) in [(false, false), (false, true), (true, false), (true, true)] {
            if joins {
                c.join_round();
            }
            c.begin(false).unwrap();
            assert_eq!(int(&mut *c, COUNT), n);
            add(&mut *c, 1, "in a read transaction").unwrap();
            assert_eq!(int(&mut *c, COUNT), n + 1);
            assert_eq!(int(&mut *other, COUNT), n);
            if keep {
                c.commit().unwrap()
            } else {
                c.rollback().unwrap()
            }
            n += keep as i64;
            assert_eq!(int(&mut *other, COUNT), n);
            assert_eq!(c.take_topics(), if keep { vec!["t".to_string()] } else { vec![] }, "joins {joins}");
        }
        // The round that ends while a call reads leaves that call its transaction.
        c.join_round();
        c.begin(false).unwrap();
        assert_eq!(int(&mut *c, COUNT), n);
        c.end_round();
        add(&mut *other, 1, "elsewhere").unwrap();
        assert_eq!(int(&mut *c, COUNT), n);
        c.commit().unwrap();
        assert_eq!(int(&mut *c, COUNT), n + 1);
        assert_eq!(db.waiting(), 0);
    }

    #[test]
    fn writers_are_held_back_only_when_they_are_ahead_of_the_checkpoints_and_never_for_long() {
        let none = Duration::ZERO;
        assert_eq!(Checkpoints::delay(0, 4000), none);
        assert_eq!(Checkpoints::delay(4000, 4000), none);
        assert_eq!(Checkpoints::delay(6000, 4000), Duration::from_micros(50));
        assert_eq!(Checkpoints::delay(3000, 2000), Duration::from_micros(50));
        assert_eq!(Checkpoints::delay(8000, 4000), Duration::from_micros(100));
        assert_eq!(Checkpoints::delay(4_000_000, 4000), PACE_MAX);
        assert_eq!(Checkpoints::delay(u32::MAX, 0), PACE_MAX);
        // A log that was started over behind the checkpoint thread's back counts from its start.
        let db = Db::new("pace", &[], QUICK, false);
        let ck = db.backend.writers.checkpoints.as_ref().unwrap();
        ck.seen.store(900, Ordering::Relaxed);
        ck.log.store(950, Ordering::Relaxed);
        assert_eq!(ck.behind(), 50);
        ck.log.store(30, Ordering::Relaxed);
        assert_eq!(ck.behind(), 30);
    }

    #[test]
    fn checkpoints_can_be_left_to_sqlite() {
        let db = Db::new("inline", &[("t", &[])], QUICK, true);
        let mut c = db.conn();
        for i in 0..50 {
            c.begin(true).unwrap();
            add(&mut *c, i, "x").unwrap();
            c.commit().unwrap();
        }
        assert_eq!(c.take_topics(), ["t"]);
        assert_eq!(int(&mut *c, "SELECT COUNT(*) FROM t"), 50);
        assert!(db.backend.writers.checkpoints.is_none());
    }

    #[test]
    fn many_writers_at_once_lose_nothing() {
        let db = Db::new("many", &[], QUICK, false);
        std::thread::scope(|s| {
            for owner in 0..8 {
                let mut c = db.conn();
                s.spawn(move || {
                    for _ in 0..150 {
                        c.begin(true).unwrap();
                        let before = int(&mut *c, &format!("SELECT COUNT(*) FROM t WHERE owner = {owner}"));
                        add(&mut *c, owner, "x").unwrap();
                        assert_eq!(int(&mut *c, &format!("SELECT COUNT(*) FROM t WHERE owner = {owner}")), before + 1);
                        c.commit().unwrap();
                    }
                });
            }
        });
        let mut c = db.conn();
        assert_eq!(
            c.query("SELECT COUNT(*), COUNT(DISTINCT id), MIN(n), MAX(n) FROM (SELECT id, COUNT(*) OVER (PARTITION BY owner) AS n FROM t)", &[]).unwrap(),
            vec![vec![Val::Int(1200), Val::Int(1200), Val::Int(150), Val::Int(150)]]
        );
    }
}

#[cfg(test)]
mod opening_tests {
    use super::*;

    /// Going over to WAL takes a lock. SQLite waits for one only once it was told how long, so
    /// that comes before anything that may need it.
    #[test]
    fn a_connection_knows_how_long_to_wait_before_it_asks_for_a_lock() {
        assert!(OPENED.starts_with("PRAGMA busy_timeout=5000;"), "{OPENED}");
        assert_eq!(OPENED.matches("busy_timeout").count(), 1, "{OPENED}");
    }

    /// The settings on a connection that waits for nothing by itself, while another holds the
    /// file: they wait for it, and the file is in WAL when they are done.
    #[test]
    fn a_database_another_process_is_busy_with_still_opens() {
        let dir = std::env::temp_dir().join(format!("kumi-opening-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("app.db");
        let holder = rusqlite::Connection::open(&path).unwrap();
        holder.execute_batch("CREATE TABLE t (id INTEGER); BEGIN EXCLUSIVE; INSERT INTO t VALUES (1);").unwrap();
        let (begun, when) = std::sync::mpsc::channel();
        let opening = {
            let path = path.clone();
            std::thread::spawn(move || {
                let c = rusqlite::Connection::open(path).unwrap();
                c.busy_timeout(std::time::Duration::ZERO).unwrap();
                begun.send(()).unwrap();
                c.execute_batch(OPENED).map(|()| c.query_row("PRAGMA journal_mode", [], |r| r.get::<_, String>(0)).unwrap())
            })
        };
        when.recv().unwrap();
        std::thread::sleep(std::time::Duration::from_millis(100));
        holder.execute_batch("COMMIT").unwrap();
        let mode = opening.join().unwrap();
        drop(holder);
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(mode.as_deref(), Ok("wal"));
    }
}
