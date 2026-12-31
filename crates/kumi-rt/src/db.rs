//! The database driver seam. Generated query code talks to `Conn` and nothing else,
//! so a second driver (Postgres) only has to implement this trait and the codegen-side
//! describer. SQL itself is not translated: an app picks one database and writes its dialect.

#[derive(Debug, Clone, PartialEq)]
pub enum Val {
    Null,
    Int(i64),
    Float(f64),
    Text(String),
}

impl From<i64> for Val {
    fn from(n: i64) -> Val {
        Val::Int(n)
    }
}
impl From<f64> for Val {
    fn from(f: f64) -> Val {
        Val::Float(f)
    }
}
impl From<bool> for Val {
    fn from(b: bool) -> Val {
        Val::Int(b as i64)
    }
}
impl From<&str> for Val {
    fn from(s: &str) -> Val {
        Val::Text(s.to_string())
    }
}
impl From<&String> for Val {
    fn from(s: &String) -> Val {
        Val::Text(s.clone())
    }
}
impl From<String> for Val {
    fn from(s: String) -> Val {
        Val::Text(s)
    }
}
impl From<crate::time::Date> for Val {
    fn from(d: crate::time::Date) -> Val {
        Val::Text(d.to_string())
    }
}
impl From<crate::time::DateTime> for Val {
    fn from(t: crate::time::DateTime) -> Val {
        Val::Text(t.to_string())
    }
}
impl<T: Into<Val>> From<Option<T>> for Val {
    fn from(o: Option<T>) -> Val {
        o.map(Into::into).unwrap_or(Val::Null)
    }
}

/// A borrowed or owned query parameter, avoiding `String` allocations when binding `&str`.
#[derive(Debug, Clone, PartialEq)]
pub enum Arg<'a> {
    Null,
    Int(i64),
    Float(f64),
    Text(&'a str),
    Owned(String),
}

impl Arg<'_> {
    pub fn to_val(&self) -> Val {
        match self {
            Arg::Null => Val::Null,
            Arg::Int(n) => Val::Int(*n),
            Arg::Float(f) => Val::Float(*f),
            Arg::Text(s) => Val::Text((*s).to_string()),
            Arg::Owned(s) => Val::Text(s.clone()),
        }
    }
}

impl From<i64> for Arg<'_> {
    #[inline]
    fn from(n: i64) -> Self {
        Arg::Int(n)
    }
}
impl From<f64> for Arg<'_> {
    #[inline]
    fn from(f: f64) -> Self {
        Arg::Float(f)
    }
}
impl From<bool> for Arg<'_> {
    #[inline]
    fn from(b: bool) -> Self {
        Arg::Int(b as i64)
    }
}
impl<'a> From<&'a str> for Arg<'a> {
    #[inline]
    fn from(s: &'a str) -> Self {
        Arg::Text(s)
    }
}
impl<'a> From<&'a String> for Arg<'a> {
    #[inline]
    fn from(s: &'a String) -> Self {
        Arg::Text(s.as_str())
    }
}
impl From<String> for Arg<'_> {
    fn from(s: String) -> Self {
        Arg::Owned(s)
    }
}
impl From<Val> for Arg<'_> {
    fn from(v: Val) -> Self {
        match v {
            Val::Null => Arg::Null,
            Val::Int(n) => Arg::Int(n),
            Val::Float(f) => Arg::Float(f),
            Val::Text(s) => Arg::Owned(s),
        }
    }
}
impl From<crate::time::Date> for Arg<'_> {
    fn from(d: crate::time::Date) -> Self {
        Arg::Owned(d.to_string())
    }
}
impl From<crate::time::DateTime> for Arg<'_> {
    fn from(t: crate::time::DateTime) -> Self {
        Arg::Owned(t.to_string())
    }
}
impl<'a, T: Into<Arg<'a>>> From<Option<T>> for Arg<'a> {
    fn from(o: Option<T>) -> Self {
        o.map(Into::into).unwrap_or(Arg::Null)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct DbError(pub String);

impl std::fmt::Display for DbError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

/// Which SQL the database speaks. An app is written for one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dialect {
    Sqlite,
    Postgres,
}

/// Runtime database ownership options configured from `[db]` in `kumi.toml`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DbOptions {
    /// When `true` (`[db] migrations = "external"`), Kumi never creates, alters, or migrates
    /// application tables and never checks `schema.sql` checksums at runtime.
    pub external_migrations: bool,
    /// Optional dedicated PostgreSQL schema (e.g. `"kumi_billing"`) for Kumi's own `kumi_*`
    /// runtime tables and `kumi_notify*()` functions so multiple services can share one database.
    pub runtime_schema: Option<&'static str>,
    /// Whether PostgreSQL live-update triggers (`kumi_live*`) may be installed on watched tables.
    /// Defaults to `true` for Kumi-managed migrations and `false` for `migrations = "external"`.
    pub live_triggers: bool,
}

impl Default for DbOptions {
    fn default() -> Self {
        Self { external_migrations: false, runtime_schema: None, live_triggers: true }
    }
}

static DB_OPTIONS: std::sync::OnceLock<DbOptions> = std::sync::OnceLock::new();

/// Configure database ownership options before starting the server.
pub fn configure_db(external_migrations: bool, runtime_schema: Option<&'static str>) {
    configure_db_full(external_migrations, runtime_schema, !external_migrations);
}

/// Configure database ownership and live-trigger options before starting the server.
pub fn configure_db_full(external_migrations: bool, runtime_schema: Option<&'static str>, live_triggers: bool) {
    let _ = DB_OPTIONS.set(DbOptions { external_migrations, runtime_schema, live_triggers });
}

/// Active database ownership options (defaults to Kumi-managed migrations in the connection schema).
pub fn db_options() -> DbOptions {
    DB_OPTIONS.get().copied().unwrap_or_default()
}

/// One database: opens connections to it and knows its dialect.
pub trait Backend: Send + Sync {
    /// Enable external change detection for the response cache after setup.
    fn watch_response_cache(&self) {}
    fn dialect(&self) -> Dialect;
    fn connect(&self) -> Result<Box<dyn Conn>, DbError>;
    /// A connection for setting the database up, before its tables exist: no change tracking.
    fn connect_for_setup(&self) -> Result<Box<dyn Conn>, DbError> {
        self.connect()
    }
    /// Called once when the server starts. A backend whose connections cannot report their own
    /// changes (see `Conn::take_topics`) listens here and calls `publish` with the live-update
    /// topics of every committed change.
    fn listen(&self, publish: Box<dyn Fn(Vec<String>) + Send + Sync>) -> Result<(), DbError> {
        let _ = publish;
        Ok(())
    }
    /// Share the server's count of open live streams so change hooks can skip live-only
    /// topic tracking when no stream is open.
    fn bind_live_open(&self, live: std::sync::Arc<std::sync::atomic::AtomicUsize>) {
        let _ = live;
    }
}

/// One connection. SQL parameters are written `?1`, `?2`, ... in every dialect; a driver whose
/// database wants another form rewrites them.
/// Leading SQL comment marker used by generated PostgreSQL queries declaring `plan = "custom"`.
/// `PgConn` strips this marker and executes via an unnamed one-shot prepared statement (`""`) so
/// PostgreSQL always plans with the actual bound parameter values instead of switching to a generic
/// plan after 5 executions. Standard SQL comment syntax keeps SQLite and wrapper layers unaffected.
pub const CUSTOM_PLAN_PREFIX: &str = "/*kumi:plan=custom*/ ";

pub trait Conn: Send {
    /// Start a transaction. `write` asks for the write lock up front.
    fn begin(&mut self, write: bool) -> Result<(), DbError>;
    /// Start a transaction at `READ COMMITTED` isolation (for PostgreSQL scripts that declare
    /// `isolation = "read committed"`). Drivers without per-transaction isolation levels fall back
    /// to `begin(write)`.
    fn begin_read_committed(&mut self, write: bool) -> Result<(), DbError> {
        self.begin(write)
    }
    fn commit(&mut self) -> Result<(), DbError>;
    fn rollback(&mut self) -> Result<(), DbError>;
    /// Run a statement, return rows affected.
    fn exec(&mut self, sql: &str, args: &[Val]) -> Result<u64, DbError>;
    /// Run an INSERT, return the new row id.
    fn insert(&mut self, sql: &str, args: &[Val]) -> Result<i64, DbError>;
    fn query(&mut self, sql: &str, args: &[Val]) -> Result<Vec<Vec<Val>>, DbError>;
    /// Run multiple read queries in order, pipelining them into a single wire round trip when
    /// supported (PostgreSQL v3 extended-query pipeline) and falling back to sequential reads
    /// otherwise (SQLite).
    fn query_pipeline(&mut self, queries: &[(&str, &[Val])]) -> Result<Vec<Vec<Vec<Val>>>, DbError> {
        let mut out = Vec::with_capacity(queries.len());
        for (sql, args) in queries {
            out.push(self.query(sql, args)?);
        }
        Ok(out)
    }
    /// Run several statements without arguments (schema, seeds).
    fn batch(&mut self, sql: &str) -> Result<(), DbError>;
    /// Live-update topics changed by committed work since the last call. Drivers without
    /// change tracking return nothing.
    fn take_topics(&mut self) -> Vec<String> {
        Vec::new()
    }
    /// Tables modified since the last reset, when lightweight dirty-table tracking is active
    /// (in-memory SQLite test databases). Returns `None` when not tracked.
    fn take_dirty_tables(&mut self) -> Option<Vec<String>> {
        None
    }
    /// For test databases: remember the rows as they are now, for `back_to_mark`. From here on
    /// the connection's transactions are savepoints inside the mark, so going back undoes
    /// committed work too, and keeps every statement the connection has prepared. False when
    /// the driver has no such thing, or cannot do it now.
    ///
    /// Two things behave otherwise inside a mark, and whoever sets one rules them out first: a
    /// deferred foreign key is not checked at a commit, and a conflict clause or trigger that
    /// rolls the transaction back (`ROLLBACK`) takes the mark with it.
    fn mark(&mut self) -> bool {
        false
    }
    /// Make the rows what they were at the mark, which stays. False when there is no mark (any more).
    fn back_to_mark(&mut self) -> bool {
        false
    }
    /// Commit everything done since the mark and forget the mark. True when there was none.
    fn leave_mark(&mut self) -> bool {
        true
    }
    /// How many rows this connection has written so far, when the driver counts them: the
    /// same number twice means that no statement changed a row in between. (Going back to a
    /// mark or rolling back changes rows without counting.)
    fn changes(&self) -> Option<u64> {
        None
    }
    /// From now on, collect for `take_topics` the topics of what this connection itself
    /// commits. `watch` is `App::watch`. For the private databases of generated tests, which
    /// no server sets up: an example can then say which live pages its call pushes.
    fn track(&mut self, watch: &[(&str, &[&str])]) -> Result<(), DbError> {
        let _ = watch;
        Ok(())
    }
    /// True when the connection can no longer be used (the server went away). A broken
    /// connection is dropped instead of going back to the pool.
    fn broken(&self) -> bool {
        false
    }
    /// A connection from the pool is about to be used for a new call. With `probe`, it has
    /// waited long enough that the other side may have closed it meanwhile: look, without a
    /// round trip, and return false if so. A database that is a file in the same process has
    /// nothing to look at.
    fn checkout(&mut self, probe: bool) -> bool {
        let _ = probe;
        true
    }
    /// True when the connection is broken and the database completed nothing on it since
    /// `checkout` (or since it was opened): it was already dead when the call that just
    /// failed on it began. A call that started with `begin` has then done nothing, and can be
    /// run again from the start on another connection.
    fn untouched(&self) -> bool {
        false
    }
    /// When the database stopped a statement of the last transaction in a way that makes
    /// running the whole transaction again the right answer (on PostgreSQL: a serialization
    /// failure, a deadlock, a cached statement gone stale): that error, once. A caller asks
    /// after rolling back, so the answer does not depend on what the code that met the error
    /// made of it. Drivers whose database never does this return nothing.
    fn take_stopped(&mut self) -> Option<DbError> {
        None
    }
    /// Let the reads that follow share one snapshot of the database, opened now unless one is
    /// open, until `end_round`. For calls whose requests had all arrived when the first of
    /// them read: whatever was committed before any of those requests was sent is in the
    /// snapshot. Anything but a read ends the round first. Drivers without it do nothing.
    fn join_round(&mut self) {}
    /// End the round, if one is open: the next read sees what has been committed meanwhile.
    fn end_round(&mut self) {}
    /// A way to stop the statement this connection is running, from another thread: the
    /// statement then fails. `None` when the driver has none (a database server is told to
    /// end the session instead).
    fn interrupter(&self) -> Option<Box<dyn Fn() + Send + Sync>> {
        None
    }
    /// True when another thread is currently waiting for the database write lock.
    fn writers_waiting(&self) -> bool {
        false
    }
    /// Promote a connection opened via `Backend::connect_for_setup` into a regular pooled
    /// server connection (installing change tracking and write serialization once tables exist).
    fn activate_for_server(&mut self) -> Result<(), DbError> {
        Ok(())
    }
    /// Mark a pooled test schema as mutated by DDL (e.g. `DROP TABLE` / `ALTER TABLE` in a seed)
    /// so the pool drops and rebuilds the schema instead of recycling it to the next test.
    fn taint_schema(&mut self) {}
    /// Release the underlying pooled connection early once a call has finished its queries
    /// (before response serialization and template rendering), returning its slot immediately.
    fn finish_db(&mut self) {}
    /// Run a statement with borrowed arguments, returning rows affected.
    fn exec_args(&mut self, sql: &str, args: &[Arg<'_>]) -> Result<u64, DbError> {
        let owned: Vec<Val> = args.iter().map(Arg::to_val).collect();
        self.exec(sql, &owned)
    }
    /// Run an INSERT with borrowed arguments, returning the new row id.
    fn insert_args(&mut self, sql: &str, args: &[Arg<'_>]) -> Result<i64, DbError> {
        let owned: Vec<Val> = args.iter().map(Arg::to_val).collect();
        self.insert(sql, &owned)
    }
    /// Stream every row of a query into `f` without allocating an intermediate `Vec<Vec<Val>>`.
    fn query_each(
        &mut self,
        sql: &str,
        args: &[Arg<'_>],
        query: &'static str,
        cols: &'static [&'static str],
        f: &mut dyn FnMut(&mut RowRef<'_>) -> Result<(), DbError>,
    ) -> Result<(), DbError> {
        let owned: Vec<Val> = args.iter().map(Arg::to_val).collect();
        for row in self.query(sql, &owned)? {
            let mut r = RowRef::vals(&row, query, cols);
            f(&mut r)?;
        }
        Ok(())
    }
    /// Read at most the first row of a query into `f`, returning whether a row existed.
    fn query_one(
        &mut self,
        sql: &str,
        args: &[Arg<'_>],
        query: &'static str,
        cols: &'static [&'static str],
        f: &mut dyn FnMut(&mut RowRef<'_>) -> Result<(), DbError>,
    ) -> Result<bool, DbError> {
        let owned: Vec<Val> = args.iter().map(Arg::to_val).collect();
        if let Some(row) = self.query(sql, &owned)?.into_iter().next() {
            let mut r = RowRef::vals(&row, query, cols);
            f(&mut r)?;
            Ok(true)
        } else {
            Ok(false)
        }
    }
}

enum RowSrc<'a> {
    Sqlite(&'a rusqlite::Row<'a>, usize),
    Vals(&'a [Val]),
}

/// Borrowed view over one result row, read column by column in order without allocating a `Vec<Val>`.
pub struct RowRef<'a> {
    src: RowSrc<'a>,
    query: &'static str,
    cols: &'static [&'static str],
    at: usize,
}

impl<'a> RowRef<'a> {
    pub(crate) fn sqlite(row: &'a rusqlite::Row<'a>, ncols: usize, query: &'static str, cols: &'static [&'static str]) -> RowRef<'a> {
        RowRef { src: RowSrc::Sqlite(row, ncols), query, cols, at: 0 }
    }
    pub fn vals(vals: &'a [Val], query: &'static str, cols: &'static [&'static str]) -> RowRef<'a> {
        RowRef { src: RowSrc::Vals(vals), query, cols, at: 0 }
    }
    #[cold]
    #[inline(never)]
    fn wrong(&self, want: &str, got: &str) -> DbError {
        let mut msg = String::new();
        if !self.query.is_empty() {
            msg.push_str(&format!("query `{}`", self.query));
            if let Some(col) = self.cols.get(self.at.wrapping_sub(1)) {
                msg.push_str(&format!(", column `{col}`"));
            }
            msg.push_str(": ");
        }
        msg.push_str(&format!("expected {want}, got {got}"));
        if got == "Null" && !self.query.is_empty() {
            msg.push_str(match self.cols.is_empty() {
                true => {
                    ". An aggregate over no rows is NULL: write COALESCE(SUM(x), 0) in the SQL, or declare the result as it can be (returns = \"scalar:int?\")"
                }
                false => ". The column can be NULL here: handle it in the SQL (COALESCE), or declare it nullable under cols (\"int?\")",
            });
        }
        DbError(msg)
    }
    #[inline]
    fn next_sqlite(&mut self) -> Result<rusqlite::types::ValueRef<'a>, DbError> {
        let idx = self.at;
        self.at += 1;
        match self.src {
            RowSrc::Sqlite(r, ncols) => {
                if idx >= ncols {
                    return Err(self.wrong("a value", "nothing: the row has fewer columns than the query declares"));
                }
                Ok(r.get_ref_unwrap(idx))
            }
            RowSrc::Vals(_) => unreachable!(),
        }
    }
    #[inline]
    fn sqlite_text(t: &[u8]) -> Result<&str, DbError> {
        std::str::from_utf8(t).map_err(|_| {
            DbError(
                "a text value in the result is not valid UTF-8, so it was not read (it would come back altered). The database holds bytes some other program stored; repair them there".into(),
            )
        })
    }
    #[cold]
    #[inline(never)]
    fn sqlite_got(v: rusqlite::types::ValueRef<'_>) -> Result<String, DbError> {
        Ok(match v {
            rusqlite::types::ValueRef::Null => "Null".to_string(),
            rusqlite::types::ValueRef::Integer(n) => format!("Int({n})"),
            rusqlite::types::ValueRef::Text(t) => format!("Text({:?})", Self::sqlite_text(t)?),
            rusqlite::types::ValueRef::Real(f) => format!("Float({f:?})"),
            rusqlite::types::ValueRef::Blob(_) => return Err(DbError("blob columns are not supported".into())),
        })
    }
    fn next_val(&mut self) -> Result<&'a Val, DbError> {
        let idx = self.at;
        self.at += 1;
        match self.src {
            RowSrc::Vals(vals) => vals.get(idx).ok_or_else(|| self.wrong("a value", "nothing: the row has fewer columns than the query declares")),
            RowSrc::Sqlite(..) => unreachable!(),
        }
    }
    #[inline]
    pub fn int(&mut self) -> Result<i64, DbError> {
        match self.src {
            RowSrc::Sqlite(..) => match self.next_sqlite()? {
                rusqlite::types::ValueRef::Integer(n) => Ok(n),
                v => Err(self.wrong("int", &Self::sqlite_got(v)?)),
            },
            RowSrc::Vals(_) => match self.next_val()? {
                Val::Int(n) => Ok(*n),
                v => Err(self.wrong("int", &format!("{v:?}"))),
            },
        }
    }
    #[inline]
    pub fn text(&mut self) -> Result<String, DbError> {
        match self.src {
            RowSrc::Sqlite(..) => match self.next_sqlite()? {
                rusqlite::types::ValueRef::Text(t) => Ok(Self::sqlite_text(t)?.to_string()),
                rusqlite::types::ValueRef::Real(f) => Ok(f.to_string()),
                v => Err(self.wrong("text", &Self::sqlite_got(v)?)),
            },
            RowSrc::Vals(_) => match self.next_val()? {
                Val::Text(s) => Ok(s.clone()),
                Val::Float(f) => Ok(f.to_string()),
                v => Err(self.wrong("text", &format!("{v:?}"))),
            },
        }
    }
    #[inline]
    pub fn float(&mut self) -> Result<f64, DbError> {
        match self.src {
            RowSrc::Sqlite(..) => match self.next_sqlite()? {
                rusqlite::types::ValueRef::Real(f) if f.is_finite() => Ok(f),
                rusqlite::types::ValueRef::Integer(n) => Ok(n as f64),
                v => Err(self.wrong("float", &Self::sqlite_got(v)?)),
            },
            RowSrc::Vals(_) => match self.next_val()? {
                Val::Float(f) if f.is_finite() => Ok(*f),
                Val::Int(n) => Ok(*n as f64),
                Val::Text(s) => s.trim().parse::<f64>().ok().filter(|f| f.is_finite()).ok_or_else(|| self.wrong("float", &format!("{s:?}"))),
                v => Err(self.wrong("float", &format!("{v:?}"))),
            },
        }
    }
    #[inline]
    pub fn opt_float(&mut self) -> Result<Option<f64>, DbError> {
        match self.src {
            RowSrc::Sqlite(..) => match self.next_sqlite()? {
                rusqlite::types::ValueRef::Null => Ok(None),
                rusqlite::types::ValueRef::Real(f) if f.is_finite() => Ok(Some(f)),
                rusqlite::types::ValueRef::Integer(n) => Ok(Some(n as f64)),
                v => Err(self.wrong("float or null", &Self::sqlite_got(v)?)),
            },
            RowSrc::Vals(_) => match self.next_val()? {
                Val::Null => Ok(None),
                Val::Float(f) if f.is_finite() => Ok(Some(*f)),
                Val::Int(n) => Ok(Some(*n as f64)),
                Val::Text(s) => s.trim().parse::<f64>().ok().filter(|f| f.is_finite()).map(Some).ok_or_else(|| self.wrong("float or null", &format!("{s:?}"))),
                v => Err(self.wrong("float or null", &format!("{v:?}"))),
            },
        }
    }
    pub fn uuid(&mut self) -> Result<String, DbError> {
        let s = self.text()?;
        crate::fmt::parse_uuid(&s).ok_or_else(|| self.wrong("a UUID (550e8400-e29b-41d4-a716-446655440000)", &format!("{s:?}")))
    }
    pub fn opt_uuid(&mut self) -> Result<Option<String>, DbError> {
        match self.opt_text()? {
            None => Ok(None),
            Some(s) => {
                crate::fmt::parse_uuid(&s).map(Some).ok_or_else(|| self.wrong("a UUID (550e8400-e29b-41d4-a716-446655440000) or null", &format!("{s:?}")))
            }
        }
    }
    pub fn json(&mut self) -> Result<String, DbError> {
        let s = self.text()?;
        crate::json::parse(&s).map_err(|_| self.wrong("valid JSON", &format!("{s:?}")))?;
        Ok(s)
    }
    pub fn opt_json(&mut self) -> Result<Option<String>, DbError> {
        match self.opt_text()? {
            None => Ok(None),
            Some(s) => {
                crate::json::parse(&s).map_err(|_| self.wrong("valid JSON or null", &format!("{s:?}")))?;
                Ok(Some(s))
            }
        }
    }
    #[inline]
    pub fn bool(&mut self) -> Result<bool, DbError> {
        self.int().map(|n| n != 0)
    }
    #[inline]
    pub fn opt_int(&mut self) -> Result<Option<i64>, DbError> {
        match self.src {
            RowSrc::Sqlite(..) => match self.next_sqlite()? {
                rusqlite::types::ValueRef::Null => Ok(None),
                rusqlite::types::ValueRef::Integer(n) => Ok(Some(n)),
                v => Err(self.wrong("int or null", &Self::sqlite_got(v)?)),
            },
            RowSrc::Vals(_) => match self.next_val()? {
                Val::Null => Ok(None),
                Val::Int(n) => Ok(Some(*n)),
                v => Err(self.wrong("int or null", &format!("{v:?}"))),
            },
        }
    }
    #[inline]
    pub fn opt_text(&mut self) -> Result<Option<String>, DbError> {
        match self.src {
            RowSrc::Sqlite(..) => match self.next_sqlite()? {
                rusqlite::types::ValueRef::Null => Ok(None),
                rusqlite::types::ValueRef::Text(t) => Ok(Some(Self::sqlite_text(t)?.to_string())),
                rusqlite::types::ValueRef::Real(f) => Ok(Some(f.to_string())),
                v => Err(self.wrong("text or null", &Self::sqlite_got(v)?)),
            },
            RowSrc::Vals(_) => match self.next_val()? {
                Val::Null => Ok(None),
                Val::Text(s) => Ok(Some(s.clone())),
                Val::Float(f) => Ok(Some(f.to_string())),
                v => Err(self.wrong("text or null", &format!("{v:?}"))),
            },
        }
    }
    pub fn opt_bool(&mut self) -> Result<Option<bool>, DbError> {
        self.opt_int().map(|o| o.map(|n| n != 0))
    }
    pub fn date(&mut self) -> Result<crate::time::Date, DbError> {
        match self.src {
            RowSrc::Sqlite(..) => match self.next_sqlite()? {
                rusqlite::types::ValueRef::Text(t) => {
                    let s = Self::sqlite_text(t)?;
                    crate::time::Date::parse(s).ok_or_else(|| self.wrong("a date (2026-12-04)", &format!("{s:?}")))
                }
                v => Err(self.wrong("a date", &Self::sqlite_got(v)?)),
            },
            RowSrc::Vals(_) => match self.next_val()? {
                Val::Text(s) => crate::time::Date::parse(s).ok_or_else(|| self.wrong("a date (2026-12-04)", &format!("{s:?}"))),
                v => Err(self.wrong("a date", &format!("{v:?}"))),
            },
        }
    }
    pub fn opt_date(&mut self) -> Result<Option<crate::time::Date>, DbError> {
        match self.src {
            RowSrc::Sqlite(..) => match self.next_sqlite()? {
                rusqlite::types::ValueRef::Null => Ok(None),
                rusqlite::types::ValueRef::Text(t) => {
                    let s = Self::sqlite_text(t)?;
                    crate::time::Date::parse(s).map(Some).ok_or_else(|| self.wrong("a date (2026-12-04) or null", &format!("{s:?}")))
                }
                v => Err(self.wrong("a date or null", &Self::sqlite_got(v)?)),
            },
            RowSrc::Vals(_) => match self.next_val()? {
                Val::Null => Ok(None),
                Val::Text(s) => crate::time::Date::parse(s).map(Some).ok_or_else(|| self.wrong("a date (2026-12-04) or null", &format!("{s:?}"))),
                v => Err(self.wrong("a date or null", &format!("{v:?}"))),
            },
        }
    }
    pub fn datetime(&mut self) -> Result<crate::time::DateTime, DbError> {
        match self.src {
            RowSrc::Sqlite(..) => match self.next_sqlite()? {
                rusqlite::types::ValueRef::Text(t) => {
                    let s = Self::sqlite_text(t)?;
                    crate::time::DateTime::parse(s).ok_or_else(|| self.wrong("a time (2026-12-04T09:30:00.000Z)", &format!("{s:?}")))
                }
                v => Err(self.wrong("a time", &Self::sqlite_got(v)?)),
            },
            RowSrc::Vals(_) => match self.next_val()? {
                Val::Text(s) => crate::time::DateTime::parse(s).ok_or_else(|| self.wrong("a time (2026-12-04T09:30:00.000Z)", &format!("{s:?}"))),
                v => Err(self.wrong("a time", &format!("{v:?}"))),
            },
        }
    }
    pub fn opt_datetime(&mut self) -> Result<Option<crate::time::DateTime>, DbError> {
        match self.src {
            RowSrc::Sqlite(..) => match self.next_sqlite()? {
                rusqlite::types::ValueRef::Null => Ok(None),
                rusqlite::types::ValueRef::Text(t) => {
                    let s = Self::sqlite_text(t)?;
                    crate::time::DateTime::parse(s).map(Some).ok_or_else(|| self.wrong("a time (2026-12-04T09:30:00.000Z) or null", &format!("{s:?}")))
                }
                v => Err(self.wrong("a time or null", &Self::sqlite_got(v)?)),
            },
            RowSrc::Vals(_) => match self.next_val()? {
                Val::Null => Ok(None),
                Val::Text(s) => {
                    crate::time::DateTime::parse(s).map(Some).ok_or_else(|| self.wrong("a time (2026-12-04T09:30:00.000Z) or null", &format!("{s:?}")))
                }
                v => Err(self.wrong("a time or null", &format!("{v:?}"))),
            },
        }
    }
}

/// One result row, read column by column in order.
pub struct Row {
    vals: std::vec::IntoIter<Val>,
    /// The script's query this row came from, and its columns, for a failed read to name.
    query: &'static str,
    cols: &'static [&'static str],
    at: usize,
}

impl Row {
    pub fn new(v: Vec<Val>) -> Row {
        Row::of(v, "", &[])
    }
    /// A row of the query `query` of a script, whose result columns are `cols` (none for a scalar).
    pub fn of(v: Vec<Val>, query: &'static str, cols: &'static [&'static str]) -> Row {
        Row { vals: v.into_iter(), query, cols, at: 0 }
    }
    fn next(&mut self) -> Result<Val, DbError> {
        self.at += 1;
        self.vals.next().ok_or_else(|| self.wrong("a value", "nothing: the row has fewer columns than the query declares"))
    }
    /// A value that is not what the spec declares. Says which query, and which column of it.
    #[cold]
    #[inline(never)]
    fn wrong(&self, want: &str, got: &str) -> DbError {
        let mut msg = String::new();
        if !self.query.is_empty() {
            msg.push_str(&format!("query `{}`", self.query));
            if let Some(col) = self.cols.get(self.at.wrapping_sub(1)) {
                msg.push_str(&format!(", column `{col}`"));
            }
            msg.push_str(": ");
        }
        msg.push_str(&format!("expected {want}, got {got}"));
        if got == "Null" && !self.query.is_empty() {
            msg.push_str(match self.cols.is_empty() {
                true => {
                    ". An aggregate over no rows is NULL: write COALESCE(SUM(x), 0) in the SQL, or declare the result as it can be (returns = \"scalar:int?\")"
                }
                false => ". The column can be NULL here: handle it in the SQL (COALESCE), or declare it nullable under cols (\"int?\")",
            });
        }
        DbError(msg)
    }
    #[inline]
    pub fn int(&mut self) -> Result<i64, DbError> {
        match self.next()? {
            Val::Int(n) => Ok(n),
            v => Err(self.wrong("int", &format!("{v:?}"))),
        }
    }
    #[inline]
    pub fn text(&mut self) -> Result<String, DbError> {
        match self.next()? {
            Val::Text(s) => Ok(s),
            Val::Float(f) => Ok(f.to_string()),
            v => Err(self.wrong("text", &format!("{v:?}"))),
        }
    }
    #[inline]
    pub fn float(&mut self) -> Result<f64, DbError> {
        match self.next()? {
            Val::Float(f) if f.is_finite() => Ok(f),
            Val::Int(n) => Ok(n as f64),
            Val::Text(s) => s.trim().parse::<f64>().ok().filter(|f| f.is_finite()).ok_or_else(|| self.wrong("float", &format!("{s:?}"))),
            v => Err(self.wrong("float", &format!("{v:?}"))),
        }
    }
    #[inline]
    pub fn opt_float(&mut self) -> Result<Option<f64>, DbError> {
        match self.next()? {
            Val::Null => Ok(None),
            Val::Float(f) if f.is_finite() => Ok(Some(f)),
            Val::Int(n) => Ok(Some(n as f64)),
            Val::Text(s) => s.trim().parse::<f64>().ok().filter(|f| f.is_finite()).map(Some).ok_or_else(|| self.wrong("float or null", &format!("{s:?}"))),
            v => Err(self.wrong("float or null", &format!("{v:?}"))),
        }
    }
    pub fn uuid(&mut self) -> Result<String, DbError> {
        let s = self.text()?;
        crate::fmt::parse_uuid(&s).ok_or_else(|| self.wrong("a UUID (550e8400-e29b-41d4-a716-446655440000)", &format!("{s:?}")))
    }
    pub fn opt_uuid(&mut self) -> Result<Option<String>, DbError> {
        match self.opt_text()? {
            None => Ok(None),
            Some(s) => {
                crate::fmt::parse_uuid(&s).map(Some).ok_or_else(|| self.wrong("a UUID (550e8400-e29b-41d4-a716-446655440000) or null", &format!("{s:?}")))
            }
        }
    }
    pub fn json(&mut self) -> Result<String, DbError> {
        let s = self.text()?;
        crate::json::parse(&s).map_err(|_| self.wrong("valid JSON", &format!("{s:?}")))?;
        Ok(s)
    }
    pub fn opt_json(&mut self) -> Result<Option<String>, DbError> {
        match self.opt_text()? {
            None => Ok(None),
            Some(s) => {
                crate::json::parse(&s).map_err(|_| self.wrong("valid JSON or null", &format!("{s:?}")))?;
                Ok(Some(s))
            }
        }
    }
    #[inline]
    pub fn bool(&mut self) -> Result<bool, DbError> {
        self.int().map(|n| n != 0)
    }
    #[inline]
    pub fn opt_int(&mut self) -> Result<Option<i64>, DbError> {
        match self.next()? {
            Val::Null => Ok(None),
            Val::Int(n) => Ok(Some(n)),
            v => Err(self.wrong("int or null", &format!("{v:?}"))),
        }
    }
    #[inline]
    pub fn opt_text(&mut self) -> Result<Option<String>, DbError> {
        match self.next()? {
            Val::Null => Ok(None),
            Val::Text(s) => Ok(Some(s)),
            Val::Float(f) => Ok(Some(f.to_string())),
            v => Err(self.wrong("text or null", &format!("{v:?}"))),
        }
    }
    pub fn opt_bool(&mut self) -> Result<Option<bool>, DbError> {
        self.opt_int().map(|o| o.map(|n| n != 0))
    }
    /// A date arrives as its text (`2026-12-04`): what SQLite stores and what PostgreSQL prints.
    pub fn date(&mut self) -> Result<crate::time::Date, DbError> {
        match self.next()? {
            Val::Text(s) => crate::time::Date::parse(&s).ok_or_else(|| self.wrong("a date (2026-12-04)", &format!("{s:?}"))),
            v => Err(self.wrong("a date", &format!("{v:?}"))),
        }
    }
    pub fn opt_date(&mut self) -> Result<Option<crate::time::Date>, DbError> {
        match self.next()? {
            Val::Null => Ok(None),
            Val::Text(s) => crate::time::Date::parse(&s).map(Some).ok_or_else(|| self.wrong("a date (2026-12-04) or null", &format!("{s:?}"))),
            v => Err(self.wrong("a date or null", &format!("{v:?}"))),
        }
    }
    /// A time arrives as text, with or without an offset; it is read into UTC.
    pub fn datetime(&mut self) -> Result<crate::time::DateTime, DbError> {
        match self.next()? {
            Val::Text(s) => crate::time::DateTime::parse(&s).ok_or_else(|| self.wrong("a time (2026-12-04T09:30:00.000Z)", &format!("{s:?}"))),
            v => Err(self.wrong("a time", &format!("{v:?}"))),
        }
    }
    pub fn opt_datetime(&mut self) -> Result<Option<crate::time::DateTime>, DbError> {
        match self.next()? {
            Val::Null => Ok(None),
            Val::Text(s) => {
                crate::time::DateTime::parse(&s).map(Some).ok_or_else(|| self.wrong("a time (2026-12-04T09:30:00.000Z) or null", &format!("{s:?}")))
            }
            v => Err(self.wrong("a time or null", &format!("{v:?}"))),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_value_that_is_not_what_was_declared_names_the_query_and_the_column() {
        // A scalar: no columns to name.
        let e = Row::of(vec![Val::Null], "paid_sum", &[]).int().unwrap_err();
        assert!(e.0.starts_with("query `paid_sum`: expected int, got Null. An aggregate over no rows is NULL"), "{e}");
        // A row: the column the value was read for.
        let mut r = Row::of(vec![Val::Int(1), Val::Null, Val::Int(3)], "latest", &["id", "note", "n"]);
        assert_eq!(r.int().ok(), Some(1));
        let e = r.text().unwrap_err();
        assert!(e.0.starts_with("query `latest`, column `note`: expected text, got Null. The column can be NULL here"), "{e}");
        let e = Row::of(vec![Val::Text("x".into())], "latest", &["id"]).opt_int().unwrap_err();
        assert_eq!(e.0, "query `latest`, column `id`: expected int or null, got Text(\"x\")");
        // A row read without a query's name says what it can.
        assert_eq!(Row::new(vec![Val::Null]).int().unwrap_err().0, "expected int, got Null");
        assert!(Row::new(vec![]).int().unwrap_err().0.contains("fewer columns than the query declares"));
    }
}
