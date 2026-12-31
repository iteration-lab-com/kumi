//! The PostgreSQL driver: our own client for the wire protocol (version 3) over TCP, with no
//! dependency. `docs/how-it-works.md` has the long version; the contract in short:
//!
//! - **Values.** Parameters and results travel as text. `int2`, `int4`, `int8` and `oid` come
//!   back as `Val::Int`; `bool` as `Val::Int(0 | 1)`; a computed `numeric` (`SUM` over a
//!   `BIGINT` column, an expression) as `Val::Int` when it is written without a fraction and
//!   fits 64 bits; everything else, including a `numeric` table column, as `Val::Text` in
//!   PostgreSQL's own text form. A `Val::Int` given for a `bool` parameter is true when it is
//!   not zero.
//! - **Parameters** are written `?1`, `?2` and rewritten to `$1`, `$2` outside strings, quoted
//!   identifiers and comments.
//! - **Transactions.** `begin(true)` is `BEGIN ISOLATION LEVEL SERIALIZABLE`, `begin(false)` is
//!   `BEGIN ISOLATION LEVEL REPEATABLE READ READ ONLY`. The BEGIN is sent together with the
//!   first statement.
//! - **Errors** from the server read `SQLSTATE <code>: <message>`, followed by the position,
//!   detail and hint when the server gave them. `sqlstate` reads the code back; `retryable` is
//!   true for a serialization failure (`40001`) and a deadlock (`40P01`), where running the
//!   whole transaction again is the right answer.
//! - **`insert`** returns the first column of the first row, so the statement needs `RETURNING`.
//! - **TLS.** `sslmode` in the URL selects `disable` (default), `prefer`, `require`, `verify-ca`,
//!   or `verify-full`, using the shared `rustls` layer (`tls.rs`) over PostgreSQL's `SSLRequest`
//!   upgrade. Set `KUMI_TLS_CA` to trust a private CA PEM bundle.
//! - **Sign-in.** With a password in the URL the server has to prove that it knows the
//!   password too (SCRAM-SHA-256). Weaker methods are refused unless the URL's `auth` setting
//!   allows them (see `Auth`).
use crate::db::{Backend, Conn, DbError, Dialect, Val};
use std::sync::{Arc, Mutex};
use std::time::Duration;

mod auth;
mod conn;
mod listen;
mod sql;
mod wire;

pub use conn::{Described, DescribedCol, PgConn};

/// For the private databases of generated tests (`Conn::track`): install the triggers a
/// server would install for `watch` in this connection's schema, listen on their channel
/// with this same connection, and keep what it hears for `take_topics`.
pub fn track(conn: &mut PgConn, watch: &[(&str, &[&str])]) -> Result<(), DbError> {
    let watch: Vec<(String, Vec<String>)> = watch.iter().map(|(t, c)| (t.to_string(), c.iter().map(|x| x.to_string()).collect())).collect();
    let channel = listen::install(conn, &watch)?;
    conn.batch(&format!("LISTEN {}", ident(&channel)))?;
    conn.hear(true);
    Ok(())
}
pub use sql::rewrite;

/// How the client lets the server sign it in: the weakest method it accepts. Each value
/// accepts the ones before it too. The server picks the method, and without TLS whoever
/// answers at the database's address is "the server", so the default with a password is the
/// one method in which the password is never handed over and the server has to show that it
/// knows it as well.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Auth {
    /// `auth=scram-sha-256`: only SCRAM-SHA-256. The default when the URL has a password.
    Scram,
    /// `auth=md5`: an MD5 answer too. It can be replayed, and cracked offline.
    Md5,
    /// `auth=password`: the password in clear text too.
    Password,
    /// `auth=any`: whatever the server asks for, including nothing at all (trust). The
    /// default when the URL has no password.
    Any,
}

impl Auth {
    fn parse(v: &str) -> Result<Auth, String> {
        match v {
            "scram-sha-256" | "scram" => Ok(Auth::Scram),
            "md5" => Ok(Auth::Md5),
            "password" => Ok(Auth::Password),
            "any" => Ok(Auth::Any),
            _ => Err(format!("unknown auth `{v}` in the database URL (known: scram-sha-256, md5, password, any)")),
        }
    }
}

/// How the connection uses TLS (`sslmode` in the database URL), following libpq semantics.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SslMode {
    /// `sslmode=disable`: plain TCP, no `SSLRequest`. The default when omitted.
    Disable,
    /// `sslmode=prefer` (or `allow`): send `SSLRequest` and upgrade to TLS when the server answers
    /// `'S'` (without verifying the certificate); fall back to plain TCP when it answers `'N'`.
    Prefer,
    /// `sslmode=require`: require TLS (`'S'`) without verifying the certificate chain or hostname.
    Require,
    /// `sslmode=verify-ca`: require TLS and verify the server certificate against trusted roots
    /// (`webpki-roots` + `KUMI_TLS_CA`), without checking the hostname.
    VerifyCa,
    /// `sslmode=verify-full`: require TLS and verify both the certificate chain and the hostname.
    VerifyFull,
}

impl SslMode {
    pub fn as_str(self) -> &'static str {
        match self {
            SslMode::Disable => "disable",
            SslMode::Prefer => "prefer",
            SslMode::Require => "require",
            SslMode::VerifyCa => "verify-ca",
            SslMode::VerifyFull => "verify-full",
        }
    }

    fn parse(v: &str) -> Result<SslMode, String> {
        match v {
            "disable" => Ok(SslMode::Disable),
            "allow" | "prefer" => Ok(SslMode::Prefer),
            "require" => Ok(SslMode::Require),
            "verify-ca" => Ok(SslMode::VerifyCa),
            "verify-full" => Ok(SslMode::VerifyFull),
            _ => Err(format!("unknown sslmode `{v}` in the database URL (known: disable, prefer, require, verify-ca, verify-full)")),
        }
    }
}

/// How the connection uses SCRAM channel binding (`channel_binding` in the database URL),
/// matching libpq (`disable`, `prefer`, `require`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChannelBinding {
    Disable,
    Prefer,
    Require,
}

impl ChannelBinding {
    fn parse(v: &str) -> Result<ChannelBinding, String> {
        match v {
            "disable" => Ok(ChannelBinding::Disable),
            "prefer" => Ok(ChannelBinding::Prefer),
            "require" => Ok(ChannelBinding::Require),
            _ => Err(format!("unknown channel_binding `{v}` in the database URL (known: disable, prefer, require)")),
        }
    }
}

/// Where and how to connect, read from a `postgres://` URL.
#[derive(Clone)]
pub struct Config {
    pub host: String,
    pub port: u16,
    pub user: String,
    pub password: Option<String>,
    pub database: String,
    pub connect_timeout: Duration,
    pub app_name: String,
    /// Passed to the server as its `options` start-up setting, for example `-c search_path=app`.
    pub options: Option<String>,
    /// The weakest sign-in method to accept.
    pub auth: Auth,
    /// Whether and how to negotiate TLS (`sslmode`).
    pub sslmode: SslMode,
    /// Whether and how to negotiate SCRAM-SHA-256-PLUS channel binding (`channel_binding`).
    pub channel_binding: ChannelBinding,
}

fn percent_decode(s: &str, what: &str) -> Result<String, String> {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' {
            // Two hexadecimal digits and nothing else: `from_str_radix` alone would take a
            // sign, and read `%+5` as the byte 5.
            let hex = s.get(i + 1..i + 3).filter(|h| h.bytes().all(|x| x.is_ascii_hexdigit())).and_then(|h| u8::from_str_radix(h, 16).ok());
            // What stands there is not shown: it may be part of the password.
            out.push(hex.ok_or_else(|| {
                format!(
                    "the {what} in the database URL has a broken %-escape: a `%` must be followed by two hexadecimal digits (a `%` itself is written `%25`)"
                )
            })?);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    if out.contains(&0) {
        return Err(format!("the {what} in the database URL contains a zero byte"));
    }
    String::from_utf8(out).map_err(|_| format!("the {what} in the database URL is not UTF-8 after decoding"))
}

impl Config {
    /// Parse `postgres://user:password@host:port/database?name=value`. Every part is
    /// percent-decoded. The port defaults to 5432, the host to `localhost`, the database to the
    /// user name. Settings: `sslmode` (`disable`, `allow`, `prefer`, `require`, `verify-ca`,
    /// `verify-full`), `connect_timeout` (seconds), `application_name`, `options`, `auth`
    /// (`scram-sha-256`, `md5`, `password` or `any`: see `Auth`). Error messages never repeat
    /// the URL, because it holds the password.
    pub fn parse(url: &str) -> Result<Config, String> {
        const FORM: &str = "postgres://user:password@host:5432/database";
        let rest = url
            .strip_prefix("postgres://")
            .or_else(|| url.strip_prefix("postgresql://"))
            .ok_or_else(|| format!("the database URL must look like {FORM} (KUMI_DB holds it)"))?;
        let rest = rest.split('#').next().unwrap_or(rest);
        let (rest, query) = rest.split_once('?').unwrap_or((rest, ""));
        let (authority, path) = rest.split_once('/').unwrap_or((rest, ""));
        let (userinfo, hostport) = match authority.rfind('@') {
            Some(i) => (&authority[..i], &authority[i + 1..]),
            None => ("", authority),
        };
        let (user, password) = match userinfo.split_once(':') {
            Some((u, p)) => (u, Some(p)),
            None => (userinfo, None),
        };
        let user = percent_decode(user, "user")?;
        if user.is_empty() {
            return Err(format!("the database URL names no user; it must look like {FORM}"));
        }
        let password = password.map(|p| percent_decode(p, "password")).transpose()?;
        if hostport.contains(',') {
            return Err("the database URL lists several hosts; this driver connects to one".into());
        }
        let (host, port) = if let Some(v6) = hostport.strip_prefix('[') {
            let (h, after) = v6.split_once(']').ok_or("the database URL has an unclosed [ in the host")?;
            (h, after.strip_prefix(':'))
        } else {
            match hostport.rsplit_once(':') {
                Some((h, p)) => (h, Some(p)),
                None => (hostport, None),
            }
        };
        let port = match port {
            None | Some("") => 5432,
            Some(p) => p.parse::<u16>().map_err(|_| "the port in the database URL is not a number between 1 and 65535".to_string())?,
        };
        let host = percent_decode(host, "host")?;
        if host.starts_with('/') {
            return Err("the database URL points at a Unix socket; this driver connects over TCP (use the host name and port)".into());
        }
        let database = percent_decode(path, "database name")?;
        let mut cfg = Config {
            host: if host.is_empty() { "localhost".into() } else { host },
            port,
            database: if database.is_empty() { user.clone() } else { database },
            user,
            password,
            connect_timeout: Duration::from_secs(10),
            app_name: "kumi".into(),
            options: None,
            auth: Auth::Any,
            sslmode: SslMode::Disable,
            channel_binding: ChannelBinding::Prefer,
        };
        cfg.auth = if cfg.password.is_some() { Auth::Scram } else { Auth::Any };
        for pair in query.split('&').filter(|p| !p.is_empty()) {
            let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
            let v = percent_decode(v, k)?;
            match k {
                "sslmode" => cfg.sslmode = SslMode::parse(&v)?,
                "channel_binding" => cfg.channel_binding = ChannelBinding::parse(&v)?,
                "connect_timeout" => {
                    let secs = v.parse::<u64>().map_err(|_| "connect_timeout in the database URL must be a number of seconds".to_string())?;
                    cfg.connect_timeout = Duration::from_secs(secs.clamp(1, 600));
                }
                "application_name" => cfg.app_name = v,
                "options" => cfg.options = Some(v),
                "auth" => cfg.auth = Auth::parse(&v)?,
                other => {
                    return Err(format!(
                        "unknown setting `{other}` in the database URL (known: sslmode, channel_binding, connect_timeout, application_name, options, auth)"
                    ));
                }
            }
        }
        Ok(cfg)
    }
}

/// One statement that makes the schema `name` for whoever is signed in. A user that may create
/// schemas in the database makes it; a role of kumi's own development server may not (that
/// right would also let it install extensions) and asks the server's function for it, which
/// makes schemas of kumi's kinds only and gives them to the role that asked.
pub fn create_schema(name: &str) -> String {
    format!(
        "DO $kumi$ BEGIN IF has_database_privilege(current_database(), 'CREATE') THEN EXECUTE format('CREATE SCHEMA %I', {0}); ELSE PERFORM kumi_own.new_schema({0}); END IF; END $kumi$",
        literal(name)
    )
}

/// The SQLSTATE of an error the server reported: the five characters after `SQLSTATE ` at the
/// very start of the text. `None` for errors that did not come from the server (a lost
/// connection, a wrong number of arguments).
pub fn sqlstate(e: &DbError) -> Option<&str> {
    let rest = e.0.strip_prefix("SQLSTATE ")?;
    let code = rest.get(..5)?;
    (rest.as_bytes().get(5) == Some(&b':')).then_some(code)
}

/// True when the error text starts with `SQLSTATE 40001:` (serialization failure) or
/// `SQLSTATE 40P01:` (deadlock). The server has undone the transaction and nothing is wrong
/// with the request: roll back and run the whole transaction again.
pub fn retryable(e: &DbError) -> bool {
    matches!(sqlstate(e), Some("40001" | "40P01"))
}

/// True when the right answer to this error is to roll back and run the whole transaction
/// again: `retryable`, or a statement this connection had prepared went stale because another
/// process changed the table under it (a rolling deploy with a migration). The statement did
/// not run, and the next attempt prepares it afresh.
pub fn rerun(e: &DbError) -> bool {
    conn::rerun(e)
}

/// After rows were loaded with ids of their own (a seed file, a test's seed): move every
/// identity and serial sequence of the current schema past the highest id its table holds, so
/// that the next row the app inserts gets a free one. A sequence is never moved back.
/// SQLite needs nothing like it: there the next id is always the highest plus one.
pub fn sync_sequences(c: &mut dyn Conn) -> Result<(), DbError> {
    c.batch(SYNC_SEQUENCES)
}

const SYNC_SEQUENCES: &str = "
DO $kumi$
DECLARE r record;
BEGIN
  FOR r IN
    SELECT c.oid::regclass::text AS tbl, a.attname AS col, pg_get_serial_sequence(c.oid::regclass::text, a.attname) AS seq
    FROM pg_class c JOIN pg_attribute a ON a.attrelid = c.oid
    WHERE c.relnamespace = current_schema()::regnamespace AND c.relkind = 'r' AND a.attnum > 0 AND NOT a.attisdropped
      AND (a.attidentity <> '' OR a.atthasdef)
  LOOP
    IF r.seq IS NOT NULL THEN
      -- A table whose highest id is below what the sequence can hold (0, a negative id) needs nothing.
      EXECUTE format('SELECT setval(%L, GREATEST(MAX(%I), (SELECT CASE WHEN is_called THEN last_value ELSE 0 END FROM %s))) FROM %s HAVING MAX(%I) >= (SELECT seqmin FROM pg_sequence WHERE seqrelid = %L::regclass)',
                     r.seq, r.col, r.seq, r.tbl, r.col, r.seq);
    END IF;
  END LOOP;
END
$kumi$";

/// `name` as a quoted identifier.
pub fn ident(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

/// `text` as a string literal (connections run with `standard_conforming_strings` on).
pub fn literal(text: &str) -> String {
    format!("'{}'", text.replace('\'', "''"))
}

/// A PostgreSQL database.
pub struct PgBackend {
    cfg: Arc<Config>,
    watch: Vec<(String, Vec<String>)>,
    listeners: Mutex<Vec<Arc<listen::Stop>>>,
}

impl PgBackend {
    /// `watch` lists each table some live page reads and the columns pages key on.
    pub fn new(cfg: Config, watch: &[(&str, &[&str])]) -> PgBackend {
        PgBackend {
            cfg: Arc::new(cfg),
            watch: watch.iter().map(|(t, c)| (t.to_string(), c.iter().map(|x| x.to_string()).collect())).collect(),
            listeners: Mutex::new(Vec::new()),
        }
    }
}

impl Backend for PgBackend {
    fn dialect(&self) -> Dialect {
        Dialect::Postgres
    }

    fn connect(&self) -> Result<Box<dyn Conn>, DbError> {
        Ok(Box::new(PgConn::connect(&self.cfg)?))
    }

    /// Install the notify triggers for the watched tables and start the listener thread.
    /// When this returns, every change committed from now on reaches `publish`.
    fn listen(&self, publish: Box<dyn Fn(Vec<String>) + Send + Sync>) -> Result<(), DbError> {
        let db_opts = crate::db::db_options();
        if !db_opts.live_triggers {
            // Live triggers disabled (default for `[db] migrations = "external"`): Kumi must NEVER
            // run `CREATE TRIGGER` on externally-owned tables. If an older build installed
            // `kumi_live*` triggers tied to this app's dedicated `runtime_schema`, clean them
            // up best-effort without failing startup if permissions are read-only.
            if db_opts.runtime_schema.is_some() {
                let mut cfg = (*self.cfg).clone();
                cfg.app_name = format!("{} (live)", cfg.app_name);
                if let Ok(mut conn) = PgConn::connect(&Arc::new(cfg)) {
                    let _ = listen::install(&mut conn, &[]);
                }
            }
            return Ok(());
        }
        if self.watch.is_empty() && std::env::var("KUMI_MIGRATE").is_ok_and(|v| v == "off") {
            return Ok(());
        }
        let mut cfg = (*self.cfg).clone();
        cfg.app_name = format!("{} (live)", cfg.app_name);
        let cfg = Arc::new(cfg);
        let mut conn = PgConn::connect(&cfg)?;
        let channel = listen::install(&mut conn, &self.watch)?;
        if self.watch.is_empty() {
            return Ok(());
        }
        conn.batch(&format!("LISTEN {}", ident(&channel)))?;
        let stop = Arc::new(listen::Stop::new(&conn));
        self.listeners.lock().unwrap().push(stop.clone());
        let tables = self.watch.iter().map(|(t, _)| t.clone()).collect();
        std::thread::Builder::new()
            .name("kumi-pg-listen".into())
            .spawn(move || listen::run(conn, cfg, channel, tables, publish, stop))
            .map_err(|e| DbError(format!("live updates: cannot start the listener thread: {e}")))?;
        Ok(())
    }
}

impl Drop for PgBackend {
    fn drop(&mut self) {
        for l in self.listeners.lock().unwrap().drain(..) {
            l.stop();
        }
    }
}

/// Ensure `search_path` in PostgreSQL startup `options` includes `runtime_schema` after the
/// application schema so unqualified queries against `kumi_*` tables resolve automatically while
/// application tables still resolve first.
pub(crate) fn with_runtime_schema(options: Option<String>, schema: &str) -> String {
    let Some(opts) = options else {
        return format!("-c search_path=public,{schema}");
    };
    if let Some(pos) = opts.find("search_path=") {
        let val_start = pos + "search_path=".len();
        let val_end = opts[val_start..].find(char::is_whitespace).map_or(opts.len(), |n| val_start + n);
        let current = &opts[val_start..val_end];
        if current.split(',').any(|part| part.trim().trim_matches('"') == schema) {
            return opts;
        }
        let mut out = String::with_capacity(opts.len() + schema.len() + 1);
        out.push_str(&opts[..val_end]);
        if !current.is_empty() {
            out.push(',');
        }
        out.push_str(schema);
        out.push_str(&opts[val_end..]);
        return out;
    }
    if opts.trim().is_empty() { format!("-c search_path=public,{schema}") } else { format!("{opts} -c search_path=public,{schema}") }
}

/// The backend for a `postgres://` URL. Only reads the URL; the first connection is made by
/// whoever uses the backend.
pub fn backend(url: &str, watch: &[(&str, &[&str])]) -> Result<Box<dyn Backend>, String> {
    let mut cfg = Config::parse(url)?;
    if let Some(rs) = crate::db::db_options().runtime_schema {
        cfg.options = Some(with_runtime_schema(cfg.options.take(), rs));
    }
    Ok(Box::new(PgBackend::new(cfg, watch)))
}

/// A connection for one test: a private schema that is removed when the connection is dropped.
struct TestConn {
    conn: PgConn,
    cfg: Config,
    schema: String,
}

impl Conn for TestConn {
    fn begin(&mut self, write: bool) -> Result<(), DbError> {
        self.conn.begin(write)
    }
    fn begin_read_committed(&mut self, write: bool) -> Result<(), DbError> {
        self.conn.begin_read_committed(write)
    }
    fn commit(&mut self) -> Result<(), DbError> {
        self.conn.commit()
    }
    fn rollback(&mut self) -> Result<(), DbError> {
        self.conn.rollback()
    }
    fn exec(&mut self, sql: &str, args: &[Val]) -> Result<u64, DbError> {
        self.conn.exec(sql, args)
    }
    fn insert(&mut self, sql: &str, args: &[Val]) -> Result<i64, DbError> {
        self.conn.insert(sql, args)
    }
    fn query(&mut self, sql: &str, args: &[Val]) -> Result<Vec<Vec<Val>>, DbError> {
        self.conn.query(sql, args)
    }
    fn query_pipeline(&mut self, queries: &[(&str, &[Val])]) -> Result<Vec<Vec<Vec<Val>>>, DbError> {
        self.conn.query_pipeline(queries)
    }
    fn batch(&mut self, sql: &str) -> Result<(), DbError> {
        self.conn.batch(sql)
    }
    fn broken(&self) -> bool {
        self.conn.broken()
    }
    fn take_stopped(&mut self) -> Option<DbError> {
        self.conn.take_stopped()
    }
}

impl Drop for TestConn {
    fn drop(&mut self) {
        let drop_schema = format!("DROP SCHEMA IF EXISTS {} CASCADE", ident(&self.schema));
        let _ = self.conn.rollback();
        if self.conn.batch(&drop_schema).is_err() {
            // The test broke the connection; clean up over a new one.
            if let Ok(mut c) = PgConn::connect(&self.cfg) {
                let _ = c.batch(&drop_schema);
            }
        }
    }
}

/// A connection with a private, empty namespace in the database named by `KUMI_TEST_PG`
/// (a `postgres://` URL): a schema with a random name is created and made the `search_path`,
/// the system tables and `schema` are loaded into it, and it is dropped with the connection.
/// Panics with what to do when the variable is missing or the database cannot be set up.
pub fn test_conn(schema: &str) -> Box<dyn Conn> {
    let url = std::env::var("KUMI_TEST_PG").unwrap_or_else(|_| {
        panic!(
            "tests of a Postgres app need a database: set KUMI_TEST_PG to a postgres:// URL (`scripts/dev-postgres.sh start` prints one for a throwaway server)"
        )
    });
    test_conn_at(&url, schema)
}

/// Extract extension names declared by `CREATE EXTENSION [IF NOT EXISTS] <name>` statements in SQL.
pub fn declared_extensions(sql: &str) -> Vec<String> {
    let mut out = Vec::new();
    for stmt in split_top_sql(sql) {
        if let Some(ext) = extension_name_of(&stmt)
            && !out.iter().any(|e| e == &ext)
        {
            out.push(ext);
        }
    }
    out
}

/// Build a PostgreSQL `search_path` for an isolated schema (`own_schema`) that also makes any
/// installed non-`plpgsql` extensions (such as `unaccent`, `pg_trgm`, `vector`) visible without
/// exposing `public` when no extensions live there.
pub fn ext_search_path(conn: &mut PgConn, own_schema: &str) -> String {
    let mut parts = vec![ident(own_schema)];
    if let Ok(rows) = conn
        .query("SELECT DISTINCT n.nspname::text FROM pg_extension e JOIN pg_namespace n ON n.oid = e.extnamespace WHERE e.extname <> 'plpgsql' ORDER BY 1", &[])
    {
        for row in rows {
            if let Some(Val::Text(ns)) = row.first()
                && !ns.is_empty()
                && ns != own_schema
                && ns != "pg_catalog"
            {
                parts.push(ident(ns));
            }
        }
    }
    parts.join(", ")
}

/// Remove `CREATE EXTENSION [IF NOT EXISTS] <ext> ...;` statements from `schema_sql` for
/// extensions already installed in `pg_extension`, so non-superuser test/check roles never
/// fail with `permission denied to create extension`.
pub fn strip_installed_extensions(conn: &mut PgConn, schema_sql: &str) -> String {
    let declared = declared_extensions(schema_sql);
    if declared.is_empty() {
        return schema_sql.to_string();
    }
    let installed: std::collections::HashSet<String> = conn
        .query("SELECT extname::text FROM pg_extension", &[])
        .unwrap_or_default()
        .into_iter()
        .filter_map(|r| match r.into_iter().next() {
            Some(Val::Text(s)) => Some(s),
            _ => None,
        })
        .collect();
    if installed.is_empty() {
        return schema_sql.to_string();
    }
    let mut kept = Vec::new();
    for stmt in split_top_sql(schema_sql) {
        if let Some(ext) = extension_name_of(&stmt)
            && installed.contains(&ext)
        {
            continue;
        }
        kept.push(stmt);
    }
    kept.join(";\n")
}

fn split_top_sql(sql: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let b = sql.as_bytes();
    let mut i = 0;
    let mut in_single = false;
    // The open literal is an `E'..'`, in which a backslash takes the character after it along.
    let mut escapes = false;
    let mut in_double = false;
    let mut dollar_tag: Option<Vec<u8>> = None;
    while i < b.len() {
        if let Some(ref tag) = dollar_tag {
            if b[i..].starts_with(tag) {
                cur.push_str(std::str::from_utf8(tag).unwrap_or(""));
                i += tag.len();
                dollar_tag = None;
                continue;
            }
            let ch = sql[i..].chars().next().unwrap();
            cur.push(ch);
            i += ch.len_utf8();
            continue;
        }
        if in_single {
            let ch = sql[i..].chars().next().unwrap();
            cur.push(ch);
            i += ch.len_utf8();
            if escapes && ch == '\\' {
                if let Some(next) = sql[i..].chars().next() {
                    cur.push(next);
                    i += next.len_utf8();
                }
            } else if ch == '\'' {
                if b.get(i) == Some(&b'\'') {
                    cur.push('\'');
                    i += 1;
                } else {
                    in_single = false;
                }
            }
            continue;
        }
        if in_double {
            let ch = sql[i..].chars().next().unwrap();
            cur.push(ch);
            i += ch.len_utf8();
            if ch == '"' {
                if b.get(i) == Some(&b'"') {
                    cur.push('"');
                    i += 1;
                } else {
                    in_double = false;
                }
            }
            continue;
        }
        if b[i..].starts_with(b"--") {
            while i < b.len() && b[i] != b'\n' {
                i += 1;
            }
            cur.push('\n');
            continue;
        }
        if b[i..].starts_with(b"/*") {
            let mut depth = 1usize;
            i += 2;
            while i < b.len() && depth > 0 {
                if b[i..].starts_with(b"/*") {
                    depth += 1;
                    i += 2;
                } else if b[i..].starts_with(b"*/") {
                    depth -= 1;
                    i += 2;
                } else {
                    i += 1;
                }
            }
            cur.push(' ');
            continue;
        }
        if b[i] == b'\'' {
            in_single = true;
            // The rule of `sql::rewrite`: that form only, not a name that ends in an `e`.
            escapes = i > 0 && matches!(b[i - 1], b'E' | b'e') && (i < 2 || !sql::ident_byte(b[i - 2]));
            cur.push('\'');
            i += 1;
            continue;
        }
        if b[i] == b'"' {
            in_double = true;
            cur.push('"');
            i += 1;
            continue;
        }
        // A `$` inside a name (`a$b$`) opens nothing.
        if b[i] == b'$' && (i == 0 || !sql::ident_byte(b[i - 1])) {
            let mut j = i + 1;
            while j < b.len() && sql::ident_byte(b[j]) {
                j += 1;
            }
            if j < b.len() && b[j] == b'$' && (j == i + 1 || !b[i + 1].is_ascii_digit()) {
                let tag = b[i..=j].to_vec();
                cur.push_str(std::str::from_utf8(&tag).unwrap_or(""));
                i = j + 1;
                dollar_tag = Some(tag);
                continue;
            }
        }
        if b[i] == b';' {
            let trimmed = cur.trim();
            if !trimmed.is_empty() {
                out.push(trimmed.to_string());
            }
            cur.clear();
            i += 1;
            continue;
        }
        let ch = sql[i..].chars().next().unwrap();
        cur.push(ch);
        i += ch.len_utf8();
    }
    let trimmed = cur.trim();
    if !trimmed.is_empty() {
        out.push(trimmed.to_string());
    }
    out
}

fn extension_name_of(stmt: &str) -> Option<String> {
    let mut words = stmt.split_whitespace();
    if !words.next()?.eq_ignore_ascii_case("create") {
        return None;
    }
    if !words.next()?.eq_ignore_ascii_case("extension") {
        return None;
    }
    let mut next = words.next()?;
    if next.eq_ignore_ascii_case("if") {
        if !words.next()?.eq_ignore_ascii_case("not") || !words.next()?.eq_ignore_ascii_case("exists") {
            return None;
        }
        next = words.next()?;
    }
    let name = next.trim_matches('"').trim_end_matches(';').to_ascii_lowercase();
    if !name.is_empty() && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-') { Some(name) } else { None }
}

/// `test_conn` for a database given by URL instead of by `KUMI_TEST_PG`.
pub fn test_conn_at(url: &str, schema: &str) -> Box<dyn Conn> {
    let cfg = Config::parse(url).unwrap_or_else(|e| panic!("the test database: {e}"));
    let mut conn = PgConn::connect(&cfg).unwrap_or_else(|e| panic!("the test database: {e}"));
    let name = format!("kumi_test_{}", crate::sha::hex(&auth::random(10)));
    let search_path = ext_search_path(&mut conn, &name);
    let effective_schema = strip_installed_extensions(&mut conn, schema);
    conn.batch(&format!("{}; SET search_path TO {search_path}", create_schema(&name)))
        .unwrap_or_else(|e| panic!("the test database: cannot create a schema for the test: {e}"));
    let mut t = TestConn { conn, cfg, schema: name };
    t.batch(&crate::sysschema::system_schema(Dialect::Postgres)).expect("system schema");
    t.batch(&effective_schema).expect("schema.sql");
    // Populate any `WITH NO DATA` materialized views in the fresh test schema so
    // `REFRESH MATERIALIZED VIEW CONCURRENTLY` works immediately in tests.
    t.batch(
        "DO $kumi_mv$ DECLARE r record; BEGIN \
         FOR r IN SELECT oid::regclass AS mv FROM pg_class \
                  WHERE relnamespace = current_schema()::regnamespace AND relkind = 'm' AND NOT relispopulated ORDER BY oid \
         LOOP EXECUTE format('REFRESH MATERIALIZED VIEW %s', r.mv); END LOOP; \
         END $kumi_mv$",
    )
    .expect("populate materialized views");
    Box::new(t)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn urls_parse() {
        let c = Config::parse("postgres://app:s%40cret%2F@db.example.com:6543/shop%20db?connect_timeout=3&application_name=x&sslmode=disable").unwrap();
        assert_eq!(
            (c.host.as_str(), c.port, c.user.as_str(), c.password.as_deref(), c.database.as_str()),
            ("db.example.com", 6543, "app", Some("s@cret/"), "shop db")
        );
        assert_eq!((c.connect_timeout, c.app_name.as_str()), (Duration::from_secs(3), "x"));
        let c = Config::parse("postgresql://app@db").unwrap();
        assert_eq!((c.host.as_str(), c.port, c.password.as_deref(), c.database.as_str()), ("db", 5432, None, "app"));
        let c = Config::parse("postgres://app:p@ss@[::1]:5433/d?options=-c%20search_path%3Dx").unwrap();
        assert_eq!((c.host.as_str(), c.port, c.password.as_deref(), c.options.as_deref()), ("::1", 5433, Some("p@ss"), Some("-c search_path=x")));
        let c = Config::parse("postgres://app:@/d").unwrap();
        assert_eq!((c.host.as_str(), c.password.as_deref()), ("localhost", Some("")));
    }

    /// A `%` is followed by two hexadecimal digits. A sign is not a digit (`%+5` was read as
    /// the byte 5), nor is half an escape; and the error does not repeat what stands there.
    #[test]
    fn a_malformed_percent_escape_is_refused_and_not_repeated() {
        for bad in ["hunter%+5", "hunter%-5", "hunter%5", "hunter%", "hunter%g0", "hunter%0g", "hunter% 5", "hunter%\u{e9}"] {
            let err = Config::parse(&format!("postgres://app:{bad}@db.example.com/shop")).err().unwrap_or_else(|| panic!("{bad} was accepted"));
            assert!(err.contains("the password in the database URL has a broken %-escape") && err.contains("two hexadecimal digits"), "{bad}: {err}");
            assert!(!err.contains("hunter"), "{bad}: {err}");
        }
        assert!(Config::parse("postgres://a%+5b@db/x").err().unwrap().contains("%-escape"));
        assert!(Config::parse("postgres://app@db/sh%+5op").err().unwrap().contains("%-escape"));
        // Well-formed ones in either case still read.
        let c = Config::parse("postgres://app:a%2fb%2Fc%25@db/x").unwrap();
        assert_eq!(c.password.as_deref(), Some("a/b/c%"));
    }

    #[test]
    fn a_password_asks_for_scram_unless_the_url_says_otherwise() {
        let auth = |u: &str| Config::parse(u).unwrap().auth;
        assert_eq!(auth("postgres://app:pw@db/d"), Auth::Scram);
        assert_eq!(auth("postgres://app:@db/d"), Auth::Scram);
        assert_eq!(auth("postgres://app@db/d"), Auth::Any);
        assert_eq!(auth("postgres://app:pw@db/d?auth=md5"), Auth::Md5);
        assert_eq!(auth("postgres://app:pw@db/d?auth=password"), Auth::Password);
        assert_eq!(auth("postgres://app:pw@db/d?auth=any"), Auth::Any);
        assert_eq!(auth("postgres://app@db/d?auth=scram-sha-256"), Auth::Scram);
        assert!(Auth::Scram < Auth::Md5 && Auth::Md5 < Auth::Password && Auth::Password < Auth::Any);
        let err = Config::parse("postgres://app:hunter2@db/d?auth=trust").err().unwrap();
        assert!(err.contains("unknown auth `trust`") && err.contains("scram-sha-256, md5, password, any") && !err.contains("hunter2"), "{err}");
    }

    #[test]
    fn bad_urls_say_why_without_the_password() {
        let err = |u: &str| Config::parse(u).err().unwrap();
        assert!(err("app.db").contains("postgres://user:password@host:5432/database"));
        assert!(err("postgres://db/x").contains("no user"));
        assert!(err("postgres://u:hunter2@db:port/x").contains("port"));
        assert!(!err("postgres://u:hunter2@db:port/x").contains("hunter2"));
        assert!(err("postgres://u:hunter2@db/x?sslmode=bogus").contains("unknown sslmode"));
        assert!(!err("postgres://u:hunter2@db/x?sslmode=bogus").contains("hunter2"));
        assert_eq!(Config::parse("postgres://u@db/x").unwrap().sslmode, SslMode::Disable);
        assert_eq!(Config::parse("postgres://u@db/x?sslmode=prefer").unwrap().sslmode, SslMode::Prefer);
        assert_eq!(Config::parse("postgres://u@db/x?sslmode=require").unwrap().sslmode, SslMode::Require);
        assert_eq!(Config::parse("postgres://u@db/x?sslmode=verify-ca").unwrap().sslmode, SslMode::VerifyCa);
        assert_eq!(Config::parse("postgres://u@db/x?sslmode=verify-full").unwrap().sslmode, SslMode::VerifyFull);
        assert_eq!(Config::parse("postgres://u@db/x").unwrap().channel_binding, ChannelBinding::Prefer);
        assert_eq!(Config::parse("postgres://u@db/x?channel_binding=disable").unwrap().channel_binding, ChannelBinding::Disable);
        assert_eq!(Config::parse("postgres://u@db/x?channel_binding=prefer").unwrap().channel_binding, ChannelBinding::Prefer);
        assert_eq!(Config::parse("postgres://u@db/x?channel_binding=require").unwrap().channel_binding, ChannelBinding::Require);
        assert!(err("postgres://u:hunter2@db/x?channel_binding=always").contains("unknown channel_binding"));
        assert!(!err("postgres://u:hunter2@db/x?channel_binding=always").contains("hunter2"));
        assert!(err("postgres://u@db/x?sslrootcert=a").contains("unknown setting"));
        assert!(err("postgres://u:%zz@db/x").contains("%-escape"));
        assert!(err("postgres://u@a,b/x").contains("several hosts"));
        assert!(err("postgres://u@%2Fvar%2Frun/x").contains("Unix socket"));
    }

    #[test]
    fn the_retry_marker() {
        let serialization = DbError("SQLSTATE 40001: could not serialize access due to concurrent update".into());
        assert_eq!(sqlstate(&serialization), Some("40001"));
        assert!(retryable(&serialization));
        assert!(retryable(&DbError("SQLSTATE 40P01: deadlock detected\n  detail: ...".into())));
        let unique = DbError("SQLSTATE 23505: duplicate key value violates unique constraint \"t_pkey\"".into());
        assert_eq!(sqlstate(&unique), Some("23505"));
        assert!(!retryable(&unique));
        // Only the start of the text counts, so data echoed in a message cannot fake the marker.
        assert_eq!(sqlstate(&DbError("postgres: connection lost: SQLSTATE 40001: x".into())), None);
        assert_eq!(sqlstate(&DbError("SQLSTATE 4000".into())), None);
    }

    #[test]
    fn quoting() {
        assert_eq!(ident("a\"b"), "\"a\"\"b\"");
        assert_eq!(literal("it's"), "'it''s'");
    }

    #[test]
    fn runtime_schema_appends_to_search_path() {
        assert_eq!(with_runtime_schema(None, "kumi"), "-c search_path=public,kumi");
        assert_eq!(with_runtime_schema(Some("-c search_path=app".into()), "kumi"), "-c search_path=app,kumi");
        assert_eq!(with_runtime_schema(Some("-c search_path=app,kumi".into()), "kumi"), "-c search_path=app,kumi");
        assert_eq!(with_runtime_schema(Some("-c statement_timeout=5000".into()), "kumi"), "-c statement_timeout=5000 -c search_path=public,kumi");
    }

    #[test]
    fn statements_split_where_the_server_ends_them() {
        let split = |sql: &str| split_top_sql(sql).iter().map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect::<Vec<_>>();
        for one in [
            r"CREATE TABLE a (b TEXT DEFAULT E'\';')",
            r"SELECT e'\\\';', 'x;y'",
            r"SELECT E'it''s; \''';'",
            "SELECT 'it''s; fine'",
            r#"SELECT "a;b", "c"";d""#,
            "DO $x$ BEGIN; END $x$",
            "DO $\u{e9}t\u{e9}$ a; $$ b; $\u{e9}t\u{e9}$",
        ] {
            assert_eq!(split(&format!("{one}; SELECT 2")), [one, "SELECT 2"], "{one}");
        }
        // A backslash is a character like any other in a plain literal, and in one that only
        // stands behind a name that ends in an `e`.
        assert_eq!(split(r"SELECT 'a\'; SELECT 2"), [r"SELECT 'a\'", "SELECT 2"]);
        assert_eq!(split(r"SELECT E'a\\'; SELECT 2"), [r"SELECT E'a\\'", "SELECT 2"]);
        assert_eq!(split(r"SELECT date'a\'; SELECT 2"), [r"SELECT date'a\'", "SELECT 2"]);
        // A dollar inside a name opens no literal.
        assert_eq!(split("SELECT a$b$; SELECT c$b$"), ["SELECT a$b$", "SELECT c$b$"]);
    }
}
