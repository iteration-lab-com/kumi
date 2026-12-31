//! SQL checks against PostgreSQL: the counterpart of `sql.rs`, with the same outputs and the
//! same diagnostics. Where SQLite is a library the CLI carries, PostgreSQL is a server, so this
//! file also finds or runs one.
//!
//! - **The server.** `KUMI_PG` (a `postgres://` URL) names one. Without it the CLI runs a
//!   private server of its own from the local PostgreSQL installation, in `<cache>/pg`, and
//!   leaves it running for the next command. `kumi clean` stops and deletes it.
//! - **The schema** is loaded once into a schema named after a checksum of `schema.sql` and
//!   found again by every later run. Queries are parsed and planned there, never run.
//! - **Types** come from the extended protocol's Describe: parameter type OIDs, and for each
//!   result column its type and the table column it comes straight from. Nullability is the
//!   catalog's `attnotnull`.
//! - **Tables read and written** come from the list PostgreSQL itself checks table privileges
//!   against: the `RTEPermissionInfo` entries of the rewritten query tree, which the server
//!   sends to a session that asks for it (`debug_print_rewritten`). Every table the statement
//!   names is in it, with the kind of access, whether it sits in a join, a subquery, a CTE or
//!   an `ON CONFLICT` clause, and whether or not the planner would later prove it unneeded.
//!   Foreign-key lookups are not in it: those are the database's business.
//! - **Whole-table scans** come from the generic plan (`EXPLAIN (GENERIC_PLAN)`, no values
//!   bound) made with sequential scans discouraged. On an empty table the planner would
//!   otherwise always scan; this way a scan node means that no index can serve the predicate,
//!   whatever the row count.
//! - **Results are remembered** per query in `.kumi/pg-check`, under a checksum of the schema
//!   and of everything the spec says about the query. A check in which nothing changed asks
//!   the server nothing.
use crate::diag::{Diag, Diags};
use crate::spec::{App, Col, Query, Returns, Spec, Ty, is_ident};
use kumi_rt::db::{Conn, DbError, Val};
use kumi_rt::json::{self, Json};
use kumi_rt::postgres::{Config, Described, PgConn};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// Remembered results do not outlive a change to anything in the CLI or the runtime: what a
/// remembered query holds (its SQL as the app will send it, its types and effects) is the
/// work of `sql::rewrite_named`, of the driver's `describe` and of this file together.
const RULES: &str = crate::driver::BUILD;

/// The oldest server the checker works with: `EXPLAIN (GENERIC_PLAN)` and the permission list
/// in the query tree both arrived in PostgreSQL 16. A running app has no such limit.
const MIN_VERSION: i64 = 16;
/// Schemas loaded for checking that are kept in the server; older ones are dropped.
const KEEP_CHECK_SCHEMAS: usize = 8;
fn sha(text: &str) -> String {
    kumi_rt::sha::hex(&kumi_rt::sha::sha256(text.as_bytes()))
}

fn ident(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

fn random_hex() -> String {
    format!("{:016x}", kumi_rt::run::fresh_seed())
}

fn text_at(row: &[Val], i: usize) -> String {
    match row.get(i) {
        Some(Val::Text(s)) => s.clone(),
        Some(Val::Int(n)) => n.to_string(),
        _ => String::new(),
    }
}

fn int_at(row: &[Val], i: usize) -> i64 {
    match row.get(i) {
        Some(Val::Int(n)) => *n,
        _ => 0,
    }
}

/// A server's error without the `SQLSTATE xxxxx: ` in front and without the character position,
/// which counts in SQL the spec's author never saw.
fn plain_msg(e: &DbError) -> String {
    plain(e)
}

fn plain(e: &DbError) -> String {
    let text = match kumi_rt::postgres::sqlstate(e) {
        Some(_) => &e.0[16..],
        None => e.0.as_str(),
    };
    let mut out = String::new();
    for (i, line) in text.lines().enumerate() {
        let line = match line.find(" (at character ") {
            Some(at) if line.ends_with("of the statement)") => &line[..at],
            _ => line,
        };
        if i > 0 {
            out.push_str("; ");
        }
        out.push_str(line.trim());
    }
    with_reason(out, e)
}

/// A refusal with `not_allowed` after it, as one sentence after another.
pub fn with_reason(msg: String, e: &DbError) -> String {
    match not_allowed(e) {
        "" => msg,
        why => format!("{}{why}", msg.trim_end_matches('.')),
    }
}

/// What is added to a refusal for lack of rights (`SQLSTATE 42501`): why the app's SQL has
/// none of a superuser's rights here, so that the answer is not looked for in the statement.
fn not_allowed(e: &DbError) -> &'static str {
    match kumi_rt::postgres::sqlstate(e) {
        Some("42501") => {
            ". An app's SQL runs as a database role that is no superuser and owns only the app's own schemas (schema.sql, seeds, migrations and queries alike): what needs more than that cannot be done from the app's files"
        }
        _ => "",
    }
}

// ---------------------------------------------------------------------------------------
// The server
// ---------------------------------------------------------------------------------------

/// Why there is no server to work with, and what to do about it.
#[derive(Clone, Debug)]
pub struct Problem {
    pub msg: String,
    pub fix: String,
}

pub struct Server {
    /// The URL, password included: for child processes, never for messages.
    pub url: String,
    cfg: Config,
    /// Run by kumi itself, as opposed to named by `KUMI_PG`.
    pub managed: bool,
    /// What the server says it is: `server_version`, for example `18.6`.
    pub version: String,
    /// kumi's own server: the password of its superuser, which the passwords of the roles
    /// the app's SQL runs as are made from. Empty for a server `KUMI_PG` names.
    secret: String,
}

static SERVER: OnceLock<Result<Server, Problem>> = OnceLock::new();
/// Minimum PostgreSQL major version required by the current app (`[db] server_version`, >= MIN_VERSION).
static REQUIRED_VERSION: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(MIN_VERSION as u32);
/// Set when a test binary was handed the server, so that the run ends with `sweep_tests`.
static TESTS_USED: AtomicBool = AtomicBool::new(false);

/// Declare the current app's minimum required PostgreSQL major version (`[db] server_version`).
pub fn require_version(min: Option<u32>) {
    if let Some(v) = min {
        let clamped = v.max(MIN_VERSION as u32);
        REQUIRED_VERSION.fetch_max(clamped, Ordering::Relaxed);
    }
}

fn required_version() -> i64 {
    (REQUIRED_VERSION.load(Ordering::Relaxed) as i64).max(MIN_VERSION)
}

#[cfg(unix)]
fn running_as_root() -> bool {
    static IS_ROOT: OnceLock<bool> = OnceLock::new();
    *IS_ROOT.get_or_init(|| {
        use std::os::unix::fs::MetadataExt;
        if let Ok(m) = std::fs::metadata("/proc/self") {
            return m.uid() == 0;
        }
        Command::new("id").arg("-u").output().ok().is_some_and(|o| o.status.success() && String::from_utf8_lossy(&o.stdout).trim() == "0")
    })
}

#[cfg(not(unix))]
fn running_as_root() -> bool {
    false
}

/// Pick an unprivileged `(uid, gid, name)` from `/etc/passwd` contents when `kumi` runs as `root`
/// (PostgreSQL refuses to run `initdb` or `postgres` as uid 0). Prefers `postgres`, then `nobody`,
/// then `daemon`.
fn parse_passwd_for_pg(contents: &str) -> Option<(u32, u32, String)> {
    let mut entries: Vec<(String, u32, u32)> = Vec::new();
    for line in contents.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut cols = line.split(':');
        let (Some(name), Some(_), Some(uid_s), Some(gid_s)) = (cols.next(), cols.next(), cols.next(), cols.next()) else {
            continue;
        };
        let (Ok(uid), Ok(gid)) = (uid_s.parse::<u32>(), gid_s.parse::<u32>()) else { continue };
        if uid > 0 && gid > 0 {
            entries.push((name.to_string(), uid, gid));
        }
    }
    for preferred in ["postgres", "nobody", "daemon"] {
        if let Some((name, uid, gid)) = entries.iter().find(|(n, _, _)| n == preferred) {
            return Some((*uid, *gid, name.clone()));
        }
    }
    entries.into_iter().next().map(|(name, uid, gid)| (uid, gid, name))
}

#[cfg(unix)]
fn unprivileged_pg_user() -> Option<(u32, u32, String)> {
    let text = std::fs::read_to_string("/etc/passwd").ok()?;
    parse_passwd_for_pg(&text)
}

#[cfg(unix)]
fn chown_tree(path: &Path, uid: u32, gid: u32) {
    let _ = std::os::unix::fs::chown(path, Some(uid), Some(gid));
    if path.is_dir() {
        for entry in std::fs::read_dir(path).into_iter().flatten().flatten() {
            chown_tree(&entry.path(), uid, gid);
        }
    }
}

#[cfg(unix)]
fn drop_privs(cmd: &mut Command, user: Option<&(u32, u32, String)>) {
    if let Some((uid, gid, name)) = user {
        use std::os::unix::process::CommandExt;
        cmd.uid(*uid).gid(*gid).env("USER", name).env("LOGNAME", name);
    }
}

#[cfg(not(unix))]
fn drop_privs(_cmd: &mut Command, _user: Option<&(u32, u32, String)>) {}

const NOT_INSTALLED_FIX: &str = "install PostgreSQL 16 or newer (Debian/Ubuntu: `sudo apt install postgresql`, Fedora: `sudo dnf install postgresql-server`, macOS: `brew install postgresql@18`); kumi then runs a private server of its own from that installation, with nothing to configure. Or point KUMI_PG at a server you already run: KUMI_PG=postgres://user:password@host:5432/database";

/// Where the server kumi runs for itself keeps its files.
pub fn dir() -> PathBuf {
    match std::env::var("KUMI_PG_DIR") {
        Ok(d) if !d.is_empty() => PathBuf::from(d),
        _ if running_as_root() => {
            #[cfg(unix)]
            let suffix = unprivileged_pg_user().map(|(_, _, n)| n).unwrap_or_else(|| "root".into());
            #[cfg(not(unix))]
            let suffix = "root".to_string();
            // Avoid placing the cluster under root's mode-0700 `~/.cache/kumi`, which the
            // unprivileged PostgreSQL user cannot traverse.
            std::env::temp_dir().join(format!("kumi-pg-{suffix}"))
        }
        _ => crate::driver::cache_dir().join("pg"),
    }
}

/// The server this process works with, found or started on first use.
pub fn server() -> Result<&'static Server, Problem> {
    SERVER.get_or_init(find_or_start).as_ref().map_err(Clone::clone)
}

/// A new connection to it.
pub fn connect() -> Result<PgConn, Problem> {
    let s = server()?;
    PgConn::connect(&s.cfg).map_err(|e| Problem {
        msg: format!("cannot connect to the PostgreSQL server at {}: {}", kumi_rt::http::redact_url(&s.url), e.0),
        fix: if s.managed {
            "run the command again; `kumi pg stop` stops kumi's own server so that the next command starts it afresh".into()
        } else {
            "check KUMI_PG".into()
        },
    })
}

/// Refuse a server too old to check against. Returns its `server_version`.
fn version_ok(c: &mut PgConn, what: &str) -> Result<String, Problem> {
    let row =
        c.query("SELECT current_setting('server_version_num')::int / 10000, current_setting('server_version')", &[]).ok().and_then(|r| r.into_iter().next());
    let v = row.as_ref().map(|r| int_at(r, 0)).unwrap_or(0);
    let need = required_version();
    if v < need {
        let why = if need > MIN_VERSION {
            format!("and this app requires PostgreSQL {need} or newer (`[db] server_version = {need}` in kumi.toml)")
        } else {
            format!("and `kumi check` needs {need} or newer to describe queries")
        };
        return Err(Problem {
            msg: format!("{what} runs PostgreSQL {v}, {why}"),
            fix: format!("check against a PostgreSQL {need}+ server: install PostgreSQL {need}+, set KUMI_PG_BIN to its bin folder, or point KUMI_PG at one"),
        });
    }
    Ok(row.map(|r| text_at(&r, 1)).unwrap_or_default())
}

/// A server's version and which server it is: the one `url` names, or kumi's own. The
/// password in a URL is not part of it (and not written anywhere).
fn stamp_of(version: &str, url: Option<&str>) -> String {
    match url {
        Some(url) => format!("PostgreSQL {version} at {}", kumi_rt::http::redact_url(url)),
        None => format!("PostgreSQL {version}, kumi's own server"),
    }
}

/// Where the version of kumi's own running server is kept, so that asking for it does not
/// take a connection: the checksum of `postmaster.pid` (which names one run of one server
/// process, whose version cannot change), then the version.
fn version_memo(dir: &Path) -> PathBuf {
    dir.join("server-version")
}

fn pid_file(dir: &Path) -> Option<String> {
    std::fs::read_to_string(dir.join("data").join("postmaster.pid")).ok().filter(|t| !t.trim().is_empty())
}

/// What a result that came from the server depends on besides what was asked: which server
/// it is and which version of PostgreSQL it runs. Results of SQL checks, of the migration
/// check and of test runs are remembered under this, so one remembered for one server or one
/// version is never taken for another's.
///
/// For kumi's own server this takes no connection and starts nothing: the version of a
/// running server is on file next to it, and for a stopped one it is the version of the
/// installation the next start would use. A server named by `KUMI_PG` is asked every time,
/// because nothing else can know whether it was upgraded or replaced since.
pub fn server_stamp() -> Result<String, Problem> {
    if std::env::var("KUMI_PG").is_ok_and(|u| !u.is_empty()) {
        let s = server()?;
        return Ok(stamp_of(&s.version, Some(&s.url)));
    }
    let dir = dir();
    let own = |version: &str| stamp_of(version, None);
    match pid_file(&dir) {
        Some(pid) => {
            let memo = std::fs::read_to_string(version_memo(&dir)).unwrap_or_default();
            if let Some((run, version)) = memo.split_once('\n')
                && run == sha(&pid)
                && !version.trim().is_empty()
            {
                return Ok(own(version.trim()));
            }
            // A run of the server nothing is on file for: ask it (and start it if that file was left by a dead one).
            Ok(own(&server()?.version))
        }
        // Not running: what the next start would run.
        None => match find_bin().and_then(|bin| run_tool(Command::new(bin.join("postgres")).arg("-V"), "postgres -V").ok()) {
            Some(text) => Ok(own(text.trim().trim_start_matches("postgres (PostgreSQL) "))),
            None => Ok(own(&server()?.version)),
        },
    }
}

fn find_or_start() -> Result<Server, Problem> {
    if let Ok(url) = std::env::var("KUMI_PG")
        && !url.is_empty()
    {
        let cfg = Config::parse(&url)
            .map_err(|e| Problem { msg: format!("KUMI_PG: {e}"), fix: "KUMI_PG must look like postgres://user:password@host:5432/database".into() })?;
        let mut c = PgConn::connect(&cfg).map_err(|e| Problem {
            msg: format!("cannot reach the PostgreSQL server KUMI_PG names ({}): {}", kumi_rt::http::redact_url(&url), e.0),
            fix: "start that server or correct KUMI_PG; unset it to let kumi run a private server from the local PostgreSQL installation".into(),
        })?;
        let version = version_ok(&mut c, "the server KUMI_PG names")?;
        return Ok(Server { url, cfg, managed: false, version, secret: String::new() });
    }
    let dir = dir();
    if let Some(s) = running(&dir) {
        return managed(s, &dir);
    }
    let internal = |what: &str, e: String| Problem { msg: format!("kumi's own PostgreSQL server in {}: {what}: {e}", dir.display()), fix: START_FIX.into() };
    std::fs::create_dir_all(&dir).map_err(|e| internal("cannot create the folder", e.to_string()))?;
    // One process creates and starts the server; others wait for it.
    let lock = dir.join("lock");
    let waited = Instant::now();
    let mut said = false;
    while std::fs::create_dir(&lock).is_err() {
        if let Some(s) = running(&dir) {
            return managed(s, &dir);
        }
        // Not silent for long: see `driver::Lock`. Who holds this lock is not written down.
        if !said && waited.elapsed().as_secs() >= 2 {
            said = true;
            eprintln!("kumi: waiting for kumi's own PostgreSQL server to be started by another kumi, which holds the lock {}", lock.display());
        }
        let stale = std::fs::metadata(&lock).and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok()).is_none_or(|d| d.as_secs() > 120);
        if stale || waited.elapsed().as_secs() > 150 {
            let _ = std::fs::remove_dir(&lock);
        } else {
            std::thread::sleep(Duration::from_millis(50));
        }
    }
    let started = match running(&dir) {
        Some(s) => Ok(s),
        None => start(&dir),
    };
    let _ = std::fs::remove_dir(&lock);
    managed(started?, &dir)
}

/// kumi's own server, running: learn its version and put it on file for `server_stamp`.
fn managed(mut s: Server, dir: &Path) -> Result<Server, Problem> {
    let mut c = PgConn::connect(&s.cfg)
        .map_err(|e| Problem { msg: format!("kumi's own PostgreSQL server in {}: cannot connect: {}", dir.display(), e.0), fix: START_FIX.into() })?;
    s.version = version_ok(&mut c, "the local PostgreSQL installation")?;
    s.managed = true;
    if let Some(pid) = pid_file(dir) {
        let memo = format!("{}\n{}\n", sha(&pid), s.version);
        if std::fs::read_to_string(version_memo(dir)).ok().as_deref() != Some(memo.as_str()) {
            let tmp = dir.join(format!("server-version.{}", std::process::id()));
            if std::fs::write(&tmp, &memo).is_err() || std::fs::rename(&tmp, version_memo(dir)).is_err() {
                let _ = std::fs::remove_file(&tmp);
            }
        }
    }
    Ok(s)
}

const START_FIX: &str = "read server.log in that folder; `kumi pg stop` followed by any command starts the server again, and `kumi clean` deletes it so that the next command creates a new one";

/// Folders that hold `initdb`, `pg_ctl`, and the `postgres` server binary, highest PostgreSQL
/// major version first. (`libpq`-only Homebrew installations ship `initdb` without `postgres`.)
/// `KUMI_PG_BIN` names one outright.
fn find_bin() -> Option<PathBuf> {
    let has = |d: &Path| d.join("initdb").is_file() && d.join("pg_ctl").is_file() && d.join("postgres").is_file();
    if let Ok(d) = std::env::var("KUMI_PG_BIN") {
        return Some(PathBuf::from(d)).filter(|d| has(d));
    }
    let mut candidates: Vec<(u32, PathBuf)> = Vec::new();
    let probe_major =
        |d: &Path| -> u32 { run_tool(Command::new(d.join("initdb")).arg("--version"), "initdb").ok().and_then(|s| parse_pg_major(&s)).unwrap_or(0) };
    // Versioned folders: parse version directly from folder name without spawning a subprocess.
    for (parent, prefix, tail) in [
        ("/usr/lib/postgresql", "", "bin"),
        ("/usr", "pgsql-", "bin"),
        ("/opt/homebrew/opt", "postgresql@", "bin"),
        ("/usr/local/opt", "postgresql@", "bin"),
        ("/Applications/Postgres.app/Contents/Versions", "", "bin"),
    ] {
        for e in std::fs::read_dir(parent).into_iter().flatten().flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            let Some(v) = name.strip_prefix(prefix).and_then(|v| v.split('.').next()?.parse::<u32>().ok()) else { continue };
            let d = e.path().join(tail);
            if has(&d) && !candidates.iter().any(|(_, p)| p == &d) {
                candidates.push((v, d));
            }
        }
    }
    if let Some(path) = std::env::var_os("PATH") {
        for d in std::env::split_paths(&path) {
            if has(&d) && !candidates.iter().any(|(_, p)| p == &d) {
                let v = probe_major(&d);
                candidates.push((v, d));
            }
        }
    }
    for extra in ["/opt/homebrew/bin", "/usr/local/bin", "/usr/local/pgsql/bin"] {
        let d = PathBuf::from(extra);
        if has(&d) && !candidates.iter().any(|(_, p)| p == &d) {
            let v = probe_major(&d);
            candidates.push((v, d));
        }
    }
    candidates.sort_by_key(|(v, _)| *v);
    candidates.pop().map(|(_, d)| d)
}

fn run_tool(cmd: &mut Command, what: &str) -> Result<String, String> {
    // Settings meant for some other server must not reach ours.
    for var in ["PGDATA", "PGPORT", "PGHOST", "PGUSER", "PGDATABASE", "PGPASSWORD", "PGOPTIONS"] {
        cmd.env_remove(var);
    }
    let out = cmd.stdin(std::process::Stdio::null()).output().map_err(|e| format!("cannot run {what}: {e}"))?;
    let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    if out.status.success() { Ok(text) } else { Err(format!("{what} failed: {}", text.trim())) }
}

/// State of kumi's own PostgreSQL server in `dir`.
enum RunningState {
    Ready(Box<Server>),
    Recovering { pid: u32, port: u16, detail: String },
    Stopped,
}

fn parse_postmaster_pid(text: &str) -> Option<(u32, u16)> {
    let mut lines = text.lines();
    let pid: u32 = lines.next()?.trim().parse().ok()?;
    let port: u16 = lines.nth(2)?.trim().parse().ok()?;
    Some((pid, port))
}

fn is_recovery_error(msg: &str) -> bool {
    let lower = msg.to_ascii_lowercase();
    lower.contains("57p03")
        || lower.contains("starting up")
        || lower.contains("in recovery")
        || lower.contains("not yet accepting connections")
        || lower.contains("shutting down")
}

/// Probe the server in `dir`: ready, live/recovering, or stopped.
fn probe_running(dir: &Path) -> RunningState {
    let Some(pid_file) = std::fs::read_to_string(dir.join("data").join("postmaster.pid")).ok() else {
        return RunningState::Stopped;
    };
    let Some((pid, port)) = parse_postmaster_pid(&pid_file) else {
        return RunningState::Stopped;
    };
    let Some(password) = std::fs::read_to_string(dir.join("password")).ok() else {
        return if alive(pid) {
            RunningState::Recovering { pid, port, detail: "postmaster is running without a readable password file".into() }
        } else {
            RunningState::Stopped
        };
    };
    let url = format!("postgres://kumi:{}@127.0.0.1:{port}/postgres", password.trim());
    let Ok(mut cfg) = Config::parse(&url) else {
        return RunningState::Stopped;
    };
    cfg.connect_timeout = Duration::from_secs(3);
    match PgConn::connect(&cfg) {
        Ok(_) => {
            cfg.connect_timeout = Duration::from_secs(10);
            let _ = std::fs::write(dir.join("port"), port.to_string());
            RunningState::Ready(Box::new(Server { url, cfg, managed: true, version: String::new(), secret: password.trim().to_string() }))
        }
        Err(e) => {
            if is_recovery_error(&e.0) || alive(pid) {
                RunningState::Recovering { pid, port, detail: e.0 }
            } else {
                RunningState::Stopped
            }
        }
    }
}

/// The server in `dir`, if one answers there.
fn running(dir: &Path) -> Option<Server> {
    match probe_running(dir) {
        RunningState::Ready(s) => Some(*s),
        _ => None,
    }
}

/// Extract the PostgreSQL major version from `initdb --version` output across platforms
/// (e.g. `initdb (PostgreSQL) 17.12 (Homebrew)`, `initdb (PostgreSQL) 18.1 (Ubuntu 18.1-1.pgdg24.04+1)`,
/// `initdb (PostgreSQL) 16.4`, `initdb (PostgreSQL) 18beta1`).
fn parse_pg_major(version_line: &str) -> Option<u32> {
    let after = version_line.find(')').map_or(version_line, |i| &version_line[i + 1..]);
    for tok in after.split_whitespace() {
        let digits: String = tok.chars().take_while(|c| c.is_ascii_digit()).collect();
        if digits.is_empty() {
            continue;
        }
        let rest = &tok[digits.len()..];
        if (rest.is_empty() || rest.starts_with('.') || rest.starts_with("beta") || rest.starts_with("rc") || rest.starts_with("devel"))
            && let Ok(major) = digits.parse::<u32>()
        {
            return Some(major);
        }
    }
    None
}

/// Create the cluster if there is none and start the server. The caller holds the lock.
fn start(dir: &Path) -> Result<Server, Problem> {
    let Some(bin) = find_bin() else {
        let looked = match std::env::var("KUMI_PG_BIN") {
            Ok(d) => format!("KUMI_PG_BIN names {d}, which does not hold `initdb` and `pg_ctl`"),
            Err(_) => "kumi looked for `initdb` and `pg_ctl` on PATH and in /usr/lib/postgresql/*/bin, /usr/pgsql-*/bin, /opt/homebrew/opt/postgresql@*/bin, /usr/local/opt/postgresql@*/bin, Postgres.app, /opt/homebrew/bin, /usr/local/bin and /usr/local/pgsql/bin".to_string(),
        };
        return Err(Problem { msg: format!("this app uses PostgreSQL, and no PostgreSQL installation was found: {looked}"), fix: NOT_INSTALLED_FIX.into() });
    };
    let fail = |e: String| Problem { msg: format!("kumi's own PostgreSQL server in {} did not start: {e}", dir.display()), fix: START_FIX.into() };
    let pg_user: Option<(u32, u32, String)> = if running_as_root() {
        #[cfg(unix)]
        {
            match unprivileged_pg_user() {
                Some(u) => Some(u),
                None => {
                    return Err(Problem {
                        msg: "running as root, and PostgreSQL refuses to run as root (no unprivileged user such as `postgres` or `nobody` was found in /etc/passwd)".into(),
                        fix: "run kumi as an unprivileged user, create a `postgres` user, or point KUMI_PG at an existing PostgreSQL server".into(),
                    });
                }
            }
        }
        #[cfg(not(unix))]
        None
    } else {
        None
    };
    let data = dir.join("data");
    let installed: u32 = parse_pg_major(&run_tool(Command::new(bin.join("initdb")).arg("--version"), "initdb").map_err(fail)?).unwrap_or(0);
    let need = required_version();
    if (installed as i64) < need {
        let why = if need > MIN_VERSION {
            format!("and this app requires PostgreSQL {need} or newer (`[db] server_version = {need}` in kumi.toml)")
        } else {
            format!("and `kumi check` needs {need} or newer to describe queries")
        };
        return Err(Problem { msg: format!("the PostgreSQL installation in {} is version {installed}, {why}", bin.display()), fix: NOT_INSTALLED_FIX.into() });
    }
    // The cluster holds nothing that cannot be built again, so one made by another major
    // version is replaced rather than upgraded.
    let made_by = std::fs::read_to_string(data.join("PG_VERSION")).ok().and_then(|v| v.trim().parse::<u32>().ok());
    if made_by.is_some_and(|v| v != installed) {
        let _ = std::fs::remove_dir_all(&data);
    }
    if !data.join("PG_VERSION").exists() {
        eprintln!("kumi: creating a private PostgreSQL server in {} (once per machine, about a second)...", dir.display());
        let _ = std::fs::remove_dir_all(&data);
        // The server listens on localhost only, but so can every other user of the machine:
        // it asks for a password, kept in a file only this user can read. One hashing round
        // is enough for a random 128-bit password and keeps opening a connection cheap.
        let password = format!("{}{}", random_hex(), random_hex());
        let pw_file = dir.join("password");
        write_private(&pw_file, &password).map_err(|e| fail(format!("{}: {e}", pw_file.display())))?;
        #[cfg(unix)]
        if let Some((uid, gid, _)) = &pg_user {
            chown_tree(dir, *uid, *gid);
        }
        let mut init = Command::new(bin.join("initdb"));
        init.arg("-D").arg(&data).args(["-U", "kumi", "--auth=scram-sha-256", "--encoding=UTF8", "--locale=C", "--no-sync", "--wal-segsize=1"]);
        init.arg(format!("--pwfile={}", pw_file.display())).args(["-c", "scram_iterations=1"]);
        drop_privs(&mut init, pg_user.as_ref());
        if let Err(e) = run_tool(&mut init, "initdb") {
            let _ = std::fs::remove_dir_all(&data);
            return Err(fail(e));
        }
    }
    // Before touching `port` or calling `pg_ctl start`, check if a postmaster is already alive and
    // recovering (e.g. after a crash or disk-full shutdown). Never overwrite `pg/port` or spawn a
    // second postmaster while recovery is in progress.
    if let RunningState::Recovering { pid, port, mut detail } = probe_running(dir) {
        let _ = std::fs::write(dir.join("port"), port.to_string());
        eprintln!("kumi: PostgreSQL (pid {pid}, port {port}) is in crash recovery; waiting for it to accept connections...");
        let until = Instant::now() + Duration::from_secs(60);
        let mut stopped = false;
        while Instant::now() < until {
            std::thread::sleep(Duration::from_millis(500));
            match probe_running(dir) {
                RunningState::Ready(s) => return Ok(*s),
                RunningState::Recovering { detail: d, .. } => detail = d,
                RunningState::Stopped => {
                    stopped = true;
                    break;
                }
            }
        }
        if !stopped {
            return Err(Problem {
                msg: format!(
                    "kumi's own PostgreSQL server in {} (pid {pid}, port {port}) is still in crash recovery and not yet accepting connections ({detail})",
                    dir.display()
                ),
                fix: format!(
                    "wait for crash recovery to finish and retry (check {}), or run `kumi pg stop && kumi clean` to recreate the local cluster",
                    dir.join("server.log").display()
                ),
            });
        }
    }
    // The port: the one asked for, the one used last time if it is still free, or any free one.
    let free = |p: u16| std::net::TcpListener::bind(("127.0.0.1", p)).is_ok();
    let port_file = dir.join("port");
    let port = match std::env::var("KUMI_PG_PORT").ok().and_then(|p| p.parse::<u16>().ok()) {
        Some(p) => p,
        None => match std::fs::read_to_string(&port_file).ok().and_then(|p| p.trim().parse::<u16>().ok()).filter(|p| free(*p)) {
            Some(p) => p,
            None => {
                std::net::TcpListener::bind(("127.0.0.1", 0)).and_then(|l| l.local_addr()).map(|a| a.port()).map_err(|e| fail(format!("no free port: {e}")))?
            }
        },
    };
    let _ = std::fs::write(&port_file, port.to_string());
    // Durability is switched off and little write-ahead log is kept: everything in this server
    // can be built again, and it should stay small on disk.
    let options = format!(
        "-p {port} -c listen_addresses=127.0.0.1 -c unix_socket_directories='' -c fsync=off -c synchronous_commit=off -c full_page_writes=off -c max_connections=300 -c max_locks_per_transaction=512 -c log_min_messages=fatal -c wal_level=minimal -c max_wal_senders=0 -c min_wal_size=2MB -c max_wal_size=16MB -c autovacuum_naptime=15s"
    );
    #[cfg(unix)]
    if let Some((uid, gid, _)) = &pg_user {
        chown_tree(dir, *uid, *gid);
    }
    let mut ctl = Command::new(bin.join("pg_ctl"));
    ctl.arg("-D").arg(&data).args(["-w", "-t", "60", "-l"]).arg(dir.join("server.log")).arg("-o").arg(options).arg("start");
    drop_privs(&mut ctl, pg_user.as_ref());
    if let Err(e) = run_tool(&mut ctl, "pg_ctl start") {
        if let RunningState::Recovering { pid, port: live_port, detail } = probe_running(dir) {
            let _ = std::fs::write(&port_file, live_port.to_string());
            return Err(Problem {
                msg: format!("kumi's own PostgreSQL server in {} (pid {pid}, port {live_port}) is in crash recovery ({detail})", dir.display()),
                fix: format!(
                    "wait for crash recovery to finish and retry (check {}), or run `kumi pg stop && kumi clean` to recreate the local cluster",
                    dir.join("server.log").display()
                ),
            });
        }
        return Err(fail(e));
    }
    running(dir).ok_or_else(|| fail("it was started, but does not answer".into()))
}

fn write_private(path: &Path, text: &str) -> std::io::Result<()> {
    use std::io::Write;
    let _ = std::fs::remove_file(path);
    let mut o = std::fs::OpenOptions::new();
    o.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        o.mode(0o600);
    }
    o.open(path)?.write_all(text.as_bytes())
}

/// Whether a process with this id exists (signal 0 asks without disturbing it).
fn alive(pid: u32) -> bool {
    Command::new("kill").arg("-0").arg(pid.to_string()).stderr(std::process::Stdio::null()).status().is_ok_and(|s| s.success())
}

/// Stop kumi's own server, if it runs. With `delete`, remove its files too.
pub fn stop(delete: bool) -> Result<bool, String> {
    stop_with(delete, false)
}

/// Rename `dir` atomically to a sibling `*.deleting.*` path first so new commands see a clean path
/// immediately, then remove it (and any leftover `*.deleting.*` siblings).
fn remove_dir_atomic(dir: &Path) -> Result<(), String> {
    if let Some(parent) = dir.parent()
        && let Some(base) = dir.file_name().and_then(|n| n.to_str())
    {
        let prefix = format!("{base}.deleting.");
        let trash = parent.join(format!("{prefix}{}.{}", std::process::id(), kumi_rt::run::now_ms()));
        let target = if std::fs::rename(dir, &trash).is_ok() { trash } else { dir.to_path_buf() };
        std::fs::remove_dir_all(&target).map_err(|e| format!("{}: {e}", target.display()))?;
        for entry in std::fs::read_dir(parent).into_iter().flatten().flatten() {
            if entry.file_name().to_string_lossy().starts_with(&prefix) {
                let _ = std::fs::remove_dir_all(entry.path());
            }
        }
        return Ok(());
    }
    std::fs::remove_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))
}

/// Stop kumi's own server, if it runs. With `force`, escalates to `SIGKILL` if the server refuses
/// to stop gracefully (for example after ENOSPC). With `delete`, atomically moves the directory
/// aside and deletes it.
pub fn stop_with(delete: bool, force: bool) -> Result<bool, String> {
    let dir = dir();
    let data = dir.join("data");
    let pid = std::fs::read_to_string(data.join("postmaster.pid")).ok().and_then(|t| t.lines().next()?.trim().parse::<u32>().ok());
    let mut was_running = false;
    if let Some(pid) = pid {
        #[cfg(unix)]
        let pg_user = if running_as_root() { unprivileged_pg_user() } else { None };
        #[cfg(not(unix))]
        let pg_user: Option<(u32, u32, String)> = None;
        let stopped = match find_bin() {
            Some(bin) => {
                let mut cmd = Command::new(bin.join("pg_ctl"));
                cmd.arg("-D").arg(&data);
                if force {
                    cmd.args(["-m", "immediate", "-w", "-t", "5", "stop"]);
                } else {
                    cmd.args(["-m", "fast", "-w", "-t", "30", "stop"]);
                }
                drop_privs(&mut cmd, pg_user.as_ref());
                run_tool(&mut cmd, "pg_ctl stop").is_ok()
            }
            None => false,
        };
        was_running = stopped;
        if !stopped && alive(pid) {
            let sig = if force { "-KILL" } else { "-INT" };
            let wait_secs = if force { 5 } else { 20 };
            let _ = Command::new("kill").arg(sig).arg(pid.to_string()).status();
            let until = Instant::now() + Duration::from_secs(wait_secs);
            while alive(pid) && Instant::now() < until {
                std::thread::sleep(Duration::from_millis(50));
            }
            if force && !alive(pid) {
                let _ = std::fs::remove_file(data.join("postmaster.pid"));
            }
            was_running = true;
        }
    }
    if delete && dir.exists() {
        if data.join("postmaster.pid").exists() && pid.is_some_and(alive) {
            return Err(format!(
                "kumi's PostgreSQL server in {} did not stop; its files were left alone (re-run with `kumi clean --force` to kill it)",
                dir.display()
            ));
        }
        remove_dir_atomic(&dir)?;
    }
    Ok(was_running)
}

/// `kumi pg ...`: look at or stop the server kumi runs for itself.
pub fn command(args: &[String]) -> i32 {
    match args.first().map(String::as_str) {
        Some("url") => match server() {
            Ok(s) => {
                println!("{}", s.url);
                0
            }
            Err(p) => {
                eprintln!("kumi: {}\n  fix: {}", p.msg, p.fix);
                1
            }
        },
        Some("status") | None => {
            if std::env::var("KUMI_PG").is_ok_and(|u| !u.is_empty()) {
                println!("KUMI_PG is set: kumi uses that server and runs none of its own");
            }
            match running(&dir()) {
                Some(s) => println!("running in {} at {}", dir().display(), kumi_rt::http::redact_url(&s.url)),
                None if dir().join("data").exists() => println!("stopped (its files are in {}; the next command that needs it starts it)", dir().display()),
                None => println!("not created yet (the first check of a postgres app creates it in {})", dir().display()),
            }
            0
        }
        Some("stop") => match stop(false) {
            Ok(true) => {
                println!("stopped");
                0
            }
            Ok(false) => {
                println!("it was not running");
                0
            }
            Err(e) => {
                eprintln!("kumi: {e}");
                1
            }
        },
        _ => {
            eprintln!(
                "usage: kumi pg [status|url|stop]\n\n  status   say whether kumi's own PostgreSQL server runs, and where (the default)\n  url      print its URL, password included, starting it if needed (for psql)\n  stop     stop it; the next command that needs it starts it again\n\n`kumi clean` stops it and deletes its files."
            );
            2
        }
    }
}

// ---------------------------------------------------------------------------------------
// Who the app's SQL runs as
// ---------------------------------------------------------------------------------------
//
// kumi's own server has a superuser, `kumi`, and this process signs in as it for its own
// housekeeping only: creating roles, creating and dropping schemas, sweeping what tests left.
// Nothing an app wrote runs on that connection. `schema.sql`, a seed, a migration, a query, an
// example's rows and the served app all run signed in as a role that is no superuser, may
// create neither roles nor databases, is a member of nothing, and owns its own schemas only:
//
// - one role per checkout of an app (`kumi_w_<checksum of name and folder>`) for the
//   throwaway schemas: those loaded for checking, the scratch schemas of the migration check
//   and the schemas of its tests;
// - one role per development database (`kumi_e_<checksum of the schema's name>`): the
//   schema `kumi serve` keeps, and one more for each named environment.
//
// So two apps on one server, an app's tests and its development data, and two environments
// of one app cannot read each other. A role cannot create a schema (it has no `CREATE` on the
// database, which would also let it install extensions): it asks `kumi_own.new_schema`,
// which makes a throwaway schema of the three kinds for whoever asks, and the one schema a
// development role is named after for that role alone.
//
// A server `KUMI_PG` names is the user's own: kumi signs in as the user that URL names
// for everything, as it always did, and says so once when that user is a superuser.

/// The schema kumi's own function lives in, and the function: see above.
const OWN_SCHEMA: &str = "kumi_own";

/// What `schema.sql`, seeds, migrations, queries and tests of the app in this process run as.
static WORK_ROLE: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);

/// Name the app this process works on: its role for checking and testing. Called where an
/// app's files are loaded.
pub fn use_app(name: &str, root: &Path) {
    let root = root.canonicalize().unwrap_or_else(|_| root.to_path_buf());
    let role = format!("kumi_w_{}", &sha(&format!("{name}\0{}", root.to_string_lossy()))[..24]);
    *WORK_ROLE.lock().unwrap_or_else(|e| e.into_inner()) = Some(role);
}

/// The role a development schema belongs to. `kumi_own.new_schema` computes the same.
fn env_role(schema: &str) -> String {
    format!("kumi_e_{}", &sha(schema)[..24])
}

fn role_password(s: &Server, role: &str) -> String {
    kumi_rt::sha::hex(&kumi_rt::sha::hmac(s.secret.as_bytes(), role.as_bytes()))[..32].to_string()
}

/// A sign-in for the app's SQL: the role's own on kumi's server, the given user's on a
/// server `KUMI_PG` names.
#[derive(Clone)]
pub struct Plain {
    /// The URL, password included: for child processes, never for messages.
    pub url: String,
    cfg: Config,
}

impl Plain {
    pub fn connect(&self) -> Result<PgConn, Problem> {
        PgConn::connect(&self.cfg).map_err(|e| Problem {
            msg: format!("cannot connect to the PostgreSQL server at {}: {}", kumi_rt::http::redact_url(&self.url), e.0),
            fix: "run the command again; `kumi pg stop` stops kumi's own server so that the next command starts it afresh".into(),
        })
    }
}

/// The roles this process has made sure of, so that it asks the server once for each.
static ROLES: std::sync::Mutex<BTreeMap<String, Plain>> = std::sync::Mutex::new(BTreeMap::new());

/// Said once per process when `KUMI_PG` names a superuser.
fn warn_superuser(s: &Server, c: &mut PgConn) {
    static SAID: std::sync::Once = std::sync::Once::new();
    SAID.call_once(|| {
        if c.query("SELECT current_setting('is_superuser')", &[]).is_ok_and(|r| r.first().is_some_and(|r| text_at(r, 0) == "on")) {
            eprintln!(
                "kumi: warning: KUMI_PG ({}) signs in as a superuser, and on a server you name kumi runs the app's SQL as the user you give it: schema.sql, seeds, migrations and queries could read and write files of that server's machine and run programs there.\n  fix: name a user that is no superuser and may create schemas (CREATE ROLE kumi_dev LOGIN PASSWORD '...'; GRANT CREATE ON DATABASE <database> TO kumi_dev), or unset KUMI_PG: on kumi's own server the app's SQL runs as a role without those rights",
                kumi_rt::http::redact_url(&s.url)
            );
        }
    });
}

/// What kumi's own server needs before a role can work in it: the function that makes a
/// schema for a role. Made once per server; asked for with one cheap statement per process.
fn housekeeping(admin: &mut PgConn) -> Result<(), Problem> {
    static DONE: OnceLock<()> = OnceLock::new();
    if DONE.get().is_some() {
        return Ok(());
    }
    let made = (|| {
        if !admin.query(&format!("SELECT 1 WHERE to_regprocedure('{OWN_SCHEMA}.new_schema(text)') IS NOT NULL"), &[])?.is_empty() {
            return Ok(());
        }
        // Runs as the superuser that owns it (SECURITY DEFINER), for the role that signed in
        // (`session_user`, which a role cannot change), and does one thing: create a schema
        // with a name of a kind kumi uses, owned by that role.
        admin.batch(&format!(
            "CREATE SCHEMA IF NOT EXISTS {OWN_SCHEMA}; \
             CREATE OR REPLACE FUNCTION {OWN_SCHEMA}.new_schema(name text) RETURNS void LANGUAGE plpgsql SECURITY DEFINER SET search_path = pg_catalog, pg_temp AS $kumi$ \
             BEGIN \
               IF name IS NULL OR length(name) > 63 OR NOT (name ~ '^kumi_(check|m|t)_[0-9a-f_]+$' \
                  OR session_user::text = 'kumi_e_' || left(encode(sha256(convert_to(name, 'UTF8')), 'hex'), 24)) THEN \
                 RAISE EXCEPTION 'kumi: this role may not create the schema %', name USING ERRCODE = '42501'; \
               END IF; \
               EXECUTE format('CREATE SCHEMA %I AUTHORIZATION %I', name, session_user); \
             END $kumi$; \
             REVOKE ALL ON FUNCTION {OWN_SCHEMA}.new_schema(text) FROM PUBLIC; \
             GRANT USAGE ON SCHEMA {OWN_SCHEMA} TO PUBLIC; \
             GRANT EXECUTE ON FUNCTION {OWN_SCHEMA}.new_schema(text) TO PUBLIC"
        ))
    })();
    match made {
        // Two commands at once: the other one made it.
        Err(e) if !plain(&e).contains("already exists") && !plain(&e).contains("concurrently") => {
            Err(Problem { msg: format!("kumi's own PostgreSQL server refused its set-up: {}", plain(&e)), fix: START_FIX.into() })
        }
        _ => {
            let _ = DONE.set(());
            Ok(())
        }
    }
}

/// The role `name` on kumi's own server, made if it is not there: a sign-in that is no
/// superuser, creates neither roles nor databases, inherits nothing and may not replicate.
/// With `schema`, that is its search path from the moment it signs in.
fn role(s: &'static Server, admin: &mut PgConn, name: &str, schema: Option<&str>) -> Result<Plain, Problem> {
    if let Some(known) = ROLES.lock().unwrap_or_else(|e| e.into_inner()).get(name) {
        return Ok(known.clone());
    }
    housekeeping(admin)?;
    let refused = |e: DbError| Problem { msg: format!("kumi's own PostgreSQL server refused to make the role `{name}`: {}", plain(&e)), fix: START_FIX.into() };
    let password = role_password(s, name);
    let port = s.cfg.port;
    let mut url = format!("postgres://{name}:{password}@127.0.0.1:{port}/postgres");
    if let Some(schema) = schema {
        url.push_str(&format!("?options=-c%20search_path%3D{schema}"));
    }
    let cfg = Config::parse(&url).map_err(|e| Problem { msg: format!("the role `{name}`: {e}"), fix: START_FIX.into() })?;
    if admin.query("SELECT 1 FROM pg_roles WHERE rolname = ?1", &[Val::from(name)]).map_err(refused)?.is_empty() {
        let made = admin
            .batch(&format!("CREATE ROLE {} LOGIN NOSUPERUSER NOCREATEDB NOCREATEROLE NOINHERIT NOREPLICATION NOBYPASSRLS PASSWORD '{password}'", ident(name)));
        // Losing the race to make it is as good as winning.
        if let Err(e) = made
            && !plain(&e).contains("already exists")
            && !plain(&e).contains("concurrently")
        {
            return Err(refused(e));
        }
        if let Some(schema) = schema {
            let _ = admin.batch(&format!("ALTER ROLE {} SET search_path = {}", ident(name), ident(schema)));
        }
    } else if let Err(e) = PgConn::connect(&cfg)
        && kumi_rt::postgres::sqlstate(&e) == Some("28P01")
    {
        // A role may change its own password, and an app's SQL runs as it: one that no longer
        // lets kumi in gets the password it should have.
        admin.batch(&format!("ALTER ROLE {} PASSWORD '{password}'", ident(name))).map_err(refused)?;
    }
    let made = Plain { url, cfg };
    ROLES.lock().unwrap_or_else(|e| e.into_inner()).insert(name.to_string(), made.clone());
    Ok(made)
}

/// The server's own sign-in as a `Plain`: what a server `KUMI_PG` names gives.
fn as_given(s: &Server, schema: Option<&str>) -> Plain {
    let mut url = s.url.clone();
    if let Some(schema) = schema {
        url.push_str(&format!("{}options=-c%20search_path%3D{schema}", if url.contains('?') { '&' } else { '?' }));
    }
    let cfg = Config::parse(&url).unwrap_or_else(|_| s.cfg.clone());
    Plain { url, cfg }
}

/// The sign-in the app of this process is checked and tested with.
pub fn work() -> Result<Plain, Problem> {
    let s = server()?;
    if !s.managed {
        warn_superuser(s, &mut connect()?);
        return Ok(as_given(s, None));
    }
    let name = WORK_ROLE.lock().unwrap_or_else(|e| e.into_inner()).clone();
    // No app was named: the role of whatever is in the folder the command runs in.
    let here = std::env::current_dir().map(|d| d.to_string_lossy().into_owned()).unwrap_or_default();
    let name = name.unwrap_or_else(|| format!("kumi_w_{}", &sha(&format!("no app\0{here}"))[..24]));
    if let Some(known) = ROLES.lock().unwrap_or_else(|e| e.into_inner()).get(&name) {
        return Ok(known.clone());
    }
    role(s, &mut connect()?, &name, None)
}

/// The sign-in of the development database in `schema`, for a connection kumi already has
/// as itself.
fn dev_role(s: &'static Server, admin: &mut PgConn, schema: &str) -> Result<Plain, Problem> {
    if !s.managed {
        warn_superuser(s, admin);
        return Ok(as_given(s, Some(schema)));
    }
    role(s, admin, &env_role(schema), Some(schema))
}

/// A statement that hands every table, view, sequence, function and type of `schema`, and the
/// schema, to `role`: for a development schema an older kumi made as the superuser.
fn hand_over(schema: &str, role: &str) -> String {
    format!(
        "DO $kumi$ DECLARE s oid := to_regnamespace({s}); r record; BEGIN \
           EXECUTE format('ALTER SCHEMA %I OWNER TO %I', {sl}, {rl}); \
           FOR r IN SELECT c.oid::regclass::text AS name, c.relkind FROM pg_class c WHERE c.relnamespace = s AND c.relkind IN ('r', 'p', 'v', 'm', 'f') LOOP \
             EXECUTE format('ALTER %s %s OWNER TO %I', CASE r.relkind WHEN 'v' THEN 'VIEW' WHEN 'm' THEN 'MATERIALIZED VIEW' WHEN 'f' THEN 'FOREIGN TABLE' ELSE 'TABLE' END, r.name, {rl}); \
           END LOOP; \
           FOR r IN SELECT c.oid::regclass::text AS name FROM pg_class c WHERE c.relnamespace = s AND c.relkind = 'S' \
                    AND NOT EXISTS (SELECT 1 FROM pg_depend d WHERE d.classid = 'pg_class'::regclass AND d.objid = c.oid AND d.deptype IN ('a', 'i')) LOOP \
             EXECUTE format('ALTER SEQUENCE %s OWNER TO %I', r.name, {rl}); \
           END LOOP; \
           FOR r IN SELECT p.oid::regprocedure::text AS name, p.prokind FROM pg_proc p WHERE p.pronamespace = s LOOP \
             EXECUTE format('ALTER %s %s OWNER TO %I', CASE r.prokind WHEN 'p' THEN 'PROCEDURE' WHEN 'a' THEN 'AGGREGATE' ELSE 'FUNCTION' END, r.name, {rl}); \
           END LOOP; \
           FOR r IN SELECT t.oid::regtype::text AS name FROM pg_type t WHERE t.typnamespace = s AND t.typtype IN ('e', 'd', 'r') LOOP \
             EXECUTE format('ALTER TYPE %s OWNER TO %I', r.name, {rl}); \
           END LOOP; \
         END $kumi$",
        s = kumi_rt::postgres::literal(schema),
        sl = kumi_rt::postgres::literal(schema),
        rl = kumi_rt::postgres::literal(role),
    )
}

// ---------------------------------------------------------------------------------------
// What the CLI needs besides checking
// ---------------------------------------------------------------------------------------

/// Cross-process kernel lock serializing `kumi test` runs that share kumi's local PostgreSQL
/// cluster (`~/.cache/kumi/pg/test.lock`). Released automatically by the OS kernel even on crash
/// or SIGKILL, so no stale lock files remain.
pub struct TestRunLock(#[allow(dead_code)] std::fs::File);

/// Acquire the shared local PostgreSQL test lock when running against kumi's own server (returns
/// `None` when `KUMI_PG` points to an external server or locking is unavailable).
pub fn lock_test_run() -> Option<TestRunLock> {
    if std::env::var("KUMI_PG").is_ok_and(|u| !u.is_empty()) {
        return None;
    }
    let dir = dir();
    let _ = std::fs::create_dir_all(&dir);
    let path = dir.join("test.lock");
    let f = std::fs::File::options().read(true).write(true).create(true).truncate(false).open(&path).ok()?;
    let started = Instant::now();
    let mut said = false;
    loop {
        match f.try_lock() {
            Ok(()) => {
                use std::io::Write as _;
                let _ = f.set_len(0);
                let _ = (&f).write_all(std::process::id().to_string().as_bytes());
                return Some(TestRunLock(f));
            }
            Err(std::fs::TryLockError::WouldBlock) => {
                if !said && started.elapsed() >= Duration::from_secs(2) {
                    said = true;
                    let holder = std::fs::read_to_string(&path).ok().map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
                    match holder {
                        Some(pid) => eprintln!("kumi: waiting for another `kumi test` (pid {pid}) sharing {}...", dir.display()),
                        None => eprintln!("kumi: waiting for another `kumi test` sharing {}...", dir.display()),
                    }
                }
                std::thread::sleep(Duration::from_millis(100));
            }
            Err(std::fs::TryLockError::Error(_)) => return None,
        }
    }
}

/// The environment a test binary of a Postgres app needs: where its database is.
/// Starts the server when this is the first thing that needs it, and sweeps any orphaned test
/// schemas left by earlier crashed runs once per process.
pub fn test_env() -> Result<Vec<(String, String)>, String> {
    // The test binary runs the app's SQL: it signs in as the app's role, not as kumi.
    let plain = work().map_err(|p| format!("{}\n  fix: {}", p.msg, p.fix))?;
    if !TESTS_USED.swap(true, Ordering::Relaxed)
        && let Ok(mut c) = connect()
    {
        drop_test_schemas(&mut c, true);
    }
    Ok(vec![("KUMI_TEST_PG".to_string(), plain.url)])
}

/// What is kept of the test schemas nobody uses, for the next run: at most 2 recent schema
/// families, up to 4 schemas per family, and at most 8 idle test schemas overall so large
/// schemas never accumulate gigabytes of relation files in `data/base`.
const KEEP_TEST_SECS: i64 = 86_400;
const KEEP_TEST_FAMILIES: usize = 2;
const KEEP_TEST_PER_FAMILY: usize = 4;
const MAX_KEEP_TEST_SCHEMAS: usize = 8;

/// Drop test schemas (`kumi_t_<family>_<random>`, see `kumi_rt::test`) that no test binary
/// holds and that are beyond what is kept; `keep` false drops every one nobody holds. A test
/// binary holds an advisory lock on each schema it uses for as long as it lives, so a schema
/// whose lock is free is in nobody's use.
fn drop_test_schemas(c: &mut PgConn, keep: bool) {
    let all = c.query(
        "SELECT n.nspname::text, split_part(COALESCE(obj_description(n.oid, 'pg_namespace'), '0'), E'\n', 1) FROM pg_namespace n WHERE n.nspname LIKE 'kumi\\_t\\_%' ORDER BY 1",
        &[],
    );
    let all: Vec<(String, i64)> = all.unwrap_or_default().iter().map(|r| (text_at(r, 0), text_at(r, 1).parse().unwrap_or(0))).collect();
    let family = |name: &str| name.rsplit_once('_').map_or(name, |(f, _)| f).to_string();
    let mut used: BTreeMap<String, i64> = BTreeMap::new();
    for (name, at) in &all {
        let e = used.entry(family(name)).or_insert(0);
        *e = (*e).max(*at);
    }
    let mut by_use: Vec<(i64, &String)> = used.iter().map(|(f, at)| (*at, f)).collect();
    by_use.sort_by(|a, b| b.cmp(a));
    let recent: BTreeSet<&String> = by_use.iter().take(KEEP_TEST_FAMILIES).map(|(_, f)| *f).collect();
    let now = kumi_rt::run::now_ms() / 1000;
    let mut kept: BTreeMap<String, usize> = BTreeMap::new();
    let mut total_kept = 0usize;
    let mut dropped = 0usize;
    for (name, at) in &all {
        let lock = [Val::Int(kumi_rt::test::TEST_LOCK), Val::from(name.as_str())];
        let free = c.query("SELECT pg_try_advisory_lock(?1::int, hashtext(?2))", &lock);
        if !free.is_ok_and(|r| r.first().is_some_and(|r| int_at(r, 0) != 0)) {
            continue;
        }
        let fam = family(name);
        let n = kept.entry(fam.clone()).or_insert(0);
        if keep && total_kept < MAX_KEEP_TEST_SCHEMAS && *at > now - KEEP_TEST_SECS && recent.contains(&fam) && *n < KEEP_TEST_PER_FAMILY {
            *n += 1;
            total_kept += 1;
            let _ = c.query("SELECT pg_advisory_unlock(?1::int, hashtext(?2))", &lock);
        } else if c.batch(&format!("DROP SCHEMA IF EXISTS {} CASCADE", ident(name))).is_ok() {
            dropped += 1;
        }
    }
    let _ = c.batch("SELECT pg_advisory_unlock_all()");
    if dropped > 0 {
        // Reclaim dead catalog tuples and unlink dropped relation files on disk promptly.
        let _ = c.batch("VACUUM pg_catalog.pg_class, pg_catalog.pg_attribute, pg_catalog.pg_depend");
        let _ = c.batch("CHECKPOINT");
    }
}

/// After a test run: test schemas are kept for the next run, within limits.
pub fn sweep_tests() {
    if !TESTS_USED.load(Ordering::Relaxed) {
        return;
    }
    if let Ok(mut c) = connect() {
        drop_test_schemas(&mut c, true);
    }
}

/// The schema `kumi serve` keeps this checkout's development database in. Two checkouts of
/// the same app each get their own.
fn dev_schema(name: &str, root: &Path) -> String {
    format!("dev_{name}_{}", &sha(&root.to_string_lossy())[..8])
}

/// The schema of one environment of this checkout (`kumi serve --env <name>`): the
/// development schema's name with the environment's after it. `None` is the default
/// environment, whose schema is the one `kumi serve` has always used.
pub fn env_schema(name: &str, root: &Path, env: Option<&str>) -> String {
    let dev = dev_schema(name, root);
    match env {
        None => dev,
        // PostgreSQL cuts a name at 63 bytes without a word; a longer one is named by checksum.
        Some(e) => Some(format!("{dev}_e_{e}")).filter(|s| s.len() <= 63).unwrap_or_else(|| format!("dev_e_{}", &sha(&format!("{dev}_e_{e}"))[..40])),
    }
}

/// `kumi clean [--force]`: remove what kumi keeps in PostgreSQL. Its own server goes entirely.
/// From a server `KUMI_PG` names, the schemas kumi made go: those loaded for checking,
/// the test schemas nobody holds, and the development schema of the app in `root`.
pub fn clean_with(root: Option<&Path>, force: bool) -> Result<(), String> {
    if !std::env::var("KUMI_PG").is_ok_and(|u| !u.is_empty()) {
        return stop_with(true, force).map(|_| ());
    }
    let mut c = connect().map_err(|p| p.msg)?;
    drop_test_schemas(&mut c, false);
    let mut gone: Vec<String> = c
        .query("SELECT nspname::text FROM pg_namespace WHERE nspname LIKE 'kumi\\_check\\_%' OR nspname LIKE 'kumi\\_m\\_%'", &[])
        .unwrap_or_default()
        .iter()
        .map(|r| text_at(r, 0))
        .collect();
    let app = root.and_then(|r| {
        let text = std::fs::read_to_string(r.join("kumi.toml")).ok()?;
        let name = text.parse::<toml::Table>().ok()?.get("name")?.as_str()?.to_string();
        Some(dev_schema(&name, r))
    });
    // The checkout's named environments go with its development schema.
    if let Some(dev) = &app {
        let named =
            format!("SELECT nspname::text FROM pg_namespace WHERE left(nspname, {}) = {}", dev.len() + 3, format_args!("'{}_e_'", dev.replace('\'', "''")));
        gone.extend(c.query(&named, &[]).unwrap_or_default().iter().map(|r| text_at(r, 0)));
    }
    gone.extend(app);
    for name in gone {
        c.batch(&format!("DROP SCHEMA IF EXISTS {} CASCADE", ident(&name))).map_err(|e| plain(&e))?;
    }
    Ok(())
}

/// The development database of `kumi serve`: a schema of its own in the server, emptied
/// when `rebuild` says the schema, the seed or a migration changed. Returns the URL the app
/// is started with; the app creates its tables there on start.
pub fn dev_database(app: &App, env: Option<&str>, rebuild: bool) -> Result<String, Problem> {
    let s = server()?;
    let mut c = connect()?;
    let schema = env_schema(&app.name, &app.root, env);
    let plain = dev_role(s, &mut c, &schema)?;
    let made = (|| {
        if rebuild {
            c.batch(&format!("DROP SCHEMA IF EXISTS {} CASCADE", ident(&schema)))?;
        }
        if !s.managed {
            return c.batch(&format!("CREATE SCHEMA IF NOT EXISTS {}", ident(&schema)));
        }
        // The schema belongs to its role. One an older kumi made belongs to kumi itself:
        // it is handed over with everything in it. One that belongs to anybody else was not
        // made for this app and is made anew.
        let role = env_role(&schema);
        let owner = c.query(
            "SELECT r.rolname::text, r.rolsuper FROM pg_namespace n JOIN pg_roles r ON r.oid = n.nspowner WHERE n.nspname = ?1",
            &[Val::from(schema.as_str())],
        )?;
        match owner.first().map(|r| (text_at(r, 0), int_at(r, 1) != 0)) {
            Some((owner, _)) if owner == role => Ok(()),
            Some((_, true)) => {
                eprintln!(
                    "kumi: the development schema `{schema}` was made by an older kumi as the server's superuser: handing it to the role `{role}`, which the app now runs as"
                );
                c.batch(&hand_over(&schema, &role))
            }
            Some(_) => c.batch(&format!("DROP SCHEMA IF EXISTS {0} CASCADE; CREATE SCHEMA {0} AUTHORIZATION {1}", ident(&schema), ident(&role))),
            None => c.batch(&format!("CREATE SCHEMA IF NOT EXISTS {} AUTHORIZATION {}", ident(&schema), ident(&role))),
        }
    })();
    made.map_err(|e| Problem {
        msg: format!("cannot prepare the development schema `{schema}`: {}", plain_msg(&e)),
        fix: "the database user needs the right to create schemas in that database".into(),
    })?;
    Ok(plain.url)
}

/// The sign-in of an environment's schema, for `kumi env`: copying into it runs the app's
/// `schema.sql`. With `read`, that role may also read the tables of the schema `read` for as
/// long as the returned connection of kumi's own says so (`done_reading`).
pub fn env_plain(schema: &str, read: Option<&str>) -> Result<Plain, Problem> {
    let s = server()?;
    let mut c = connect()?;
    let plain = dev_role(s, &mut c, schema)?;
    if s.managed
        && let Some(from) = read
    {
        let role = env_role(schema);
        c.batch(&format!(
            "GRANT USAGE ON SCHEMA {0} TO {1}; GRANT SELECT ON ALL TABLES IN SCHEMA {0} TO {1}; GRANT SELECT ON ALL SEQUENCES IN SCHEMA {0} TO {1}",
            ident(from),
            ident(&role)
        ))
        .map_err(|e| Problem { msg: format!("cannot let the environment's role read `{from}`: {}", plain_msg(&e)), fix: START_FIX.into() })?;
    }
    Ok(plain)
}

/// Take back what `env_plain` granted for a copy.
pub fn done_reading(schema: &str, from: &str) {
    if let (Ok(s), Ok(mut c)) = (server(), connect())
        && s.managed
    {
        let role = env_role(schema);
        let _ = c.batch(&format!(
            "REVOKE ALL ON ALL TABLES IN SCHEMA {0} FROM {1}; REVOKE ALL ON ALL SEQUENCES IN SCHEMA {0} FROM {1}; REVOKE ALL ON SCHEMA {0} FROM {1}",
            ident(from),
            ident(&role)
        ));
    }
}

/// An environment's schema is gone: its role goes with it.
pub fn drop_env_role(schema: &str) {
    if let (Ok(s), Ok(mut c)) = (server(), connect())
        && s.managed
    {
        let _ = c.batch(&format!("DROP ROLE IF EXISTS {}", ident(&env_role(schema))));
    }
}

/// A connection with a new, empty schema of its own as its search path, for the migration
/// check. Returns the schema's name; the caller drops it.
pub fn scratch() -> Result<(PgConn, String), Problem> {
    // Migrations are the app's SQL: the schema they are tried in belongs to the app's role.
    let mut c = work()?.connect()?;
    let name = format!("kumi_m_{}", random_hex());
    let search_path = kumi_rt::postgres::ext_search_path(&mut c, &name);
    let made = c
        .batch(&format!("{}; SET search_path TO {search_path}", kumi_rt::postgres::create_schema(&name)))
        .and_then(|_| c.batch(&kumi_rt::sysschema::system_schema(kumi_rt::db::Dialect::Postgres)))
        .and_then(|_| c.batch("SET client_min_messages = warning"));
    made.map_err(|e| Problem {
        msg: format!("cannot create a scratch schema: {}", plain(&e)),
        fix: "the database user needs the right to create schemas in that database".into(),
    })?;
    Ok((c, name))
}

// ---------------------------------------------------------------------------------------
// Reading what the server reports
// ---------------------------------------------------------------------------------------

const ACL_INSERT: u32 = 1;
const ACL_SELECT: u32 = 2;
const ACL_UPDATE: u32 = 4;
const ACL_DELETE: u32 = 8;

/// What the rewritten query tree says about a statement.
#[derive(Debug, Default, PartialEq)]
struct Tree {
    /// Not SELECT, INSERT, UPDATE, DELETE or MERGE.
    utility: bool,
    /// `FOR UPDATE`, `FOR SHARE` and their kin, anywhere in the statement.
    row_locks: bool,
    /// Every table the statement needs a privilege on: `(table OID, privileges)`.
    perms: Vec<(u32, u32)>,
    /// The OID of every function the statement calls.
    functions: BTreeSet<u32>,
}

/// Read a tree as PostgreSQL prints it (`debug_print_rewritten`, not pretty-printed).
/// Only node names and field labels are matched. They cannot be forged from inside the SQL:
/// names from the statement are printed with their spaces and braces escaped, and constants
/// as byte values.
fn read_tree(dump: &str) -> Option<Tree> {
    let number = |at: usize| dump[at..].split(|c: char| !c.is_ascii_digit()).next().and_then(|n| n.parse::<u32>().ok());
    let utility_at = dump.find(":utilityStmt ")? + ":utilityStmt ".len();
    let mut t = Tree {
        utility: !dump[utility_at..].starts_with("<>"),
        row_locks: dump.contains(":hasForUpdate true") || dump.contains(":rowMarks ("),
        ..Tree::default()
    };
    const NODE: &str = "{RTEPERMISSIONINFO :relid ";
    const PERMS: &str = " :requiredPerms ";
    let mut from = 0;
    while let Some(found) = dump[from..].find(NODE) {
        let at = from + found + NODE.len();
        let relid = number(at)?;
        let perms_at = at + dump[at..].find(PERMS)? + PERMS.len();
        t.perms.push((relid, number(perms_at)?));
        from = perms_at;
    }
    const CALL: &str = "{FUNCEXPR :funcid ";
    from = 0;
    while let Some(found) = dump[from..].find(CALL) {
        from += found + CALL.len();
        t.functions.insert(number(from)?);
    }
    Some(t)
}

/// Built-in functions a script query may not call, by OID (these have not changed since
/// PostgreSQL 8): each changes something that outlives the call's transaction, on a connection
/// that the next request will be handed.
const SESSION_FUNCTIONS: &[(u32, &str, &str)] = &[
    (
        2078,
        "set_config",
        "it changes a setting of the connection, which the pool then hands to other requests. A setting belongs in the database URL (`options=-c name=value`) or on the database role",
    ),
    (1576, "setval", "a sequence is not rolled back with the call and is not in the declared effects. Let the identity column hand out ids"),
    (1765, "setval", "a sequence is not rolled back with the call and is not in the declared effects. Let the identity column hand out ids"),
];

/// True when `cond`, an index condition as EXPLAIN prints it, constrains column `col` of the
/// index's own table. The index's columns are printed bare; other tables' with their alias.
fn mentions(cond: &str, col: &str) -> bool {
    let b = cond.as_bytes();
    let mut i = 0;
    let mut after_dot = false;
    while i < b.len() {
        let c = b[i];
        if matches!(c, b'e' | b'E') && b.get(i + 1) == Some(&b'\'') {
            i += 2;
            while i < b.len() {
                if b[i] == b'\\' {
                    i += 2;
                } else if b[i] == b'\'' {
                    if b.get(i + 1) == Some(&b'\'') {
                        i += 2;
                    } else {
                        i += 1;
                        break;
                    }
                } else {
                    i += 1;
                }
            }
            after_dot = false;
        } else if c == b'\'' {
            i += 1;
            while i < b.len() {
                if b[i] == b'\'' {
                    if b.get(i + 1) == Some(&b'\'') {
                        i += 2;
                    } else {
                        i += 1;
                        break;
                    }
                } else {
                    i += 1;
                }
            }
            after_dot = false;
        } else if c == b'"' {
            let start = i + 1;
            i += 1;
            while i < b.len() && !(b[i] == b'"' && b.get(i + 1) != Some(&b'"')) {
                i += if b[i] == b'"' { 2 } else { 1 };
            }
            if !after_dot && cond.get(start..i).is_some_and(|name| name.replace("\"\"", "\"") == col) {
                return true;
            }
            i += 1;
            after_dot = false;
        } else if c.is_ascii_alphabetic() || c == b'_' || c >= 0x80 {
            let start = i;
            while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'_' || b[i] == b'$' || b[i] >= 0x80) {
                i += 1;
            }
            if !after_dot && &cond[start..i] == col {
                return true;
            }
            after_dot = false;
        } else {
            after_dot = c == b'.';
            i += 1;
        }
    }
    false
}

/// True when `sql` contains `keyword` as an unquoted standalone SQL keyword (not inside a string,
/// quoted identifier, dollar-quoted body, comment, or qualified identifier like `t.offset`).
fn has_sql_keyword(sql: &str, keyword: &str) -> bool {
    let b = sql.as_bytes();
    let len = b.len();
    let is_word = |c: u8| c.is_ascii_alphanumeric() || c == b'_' || c == b'$' || c >= 0x80;
    let mut i = 0;
    let mut after_dot = false;
    while i < len {
        let c = b[i];
        if c == b'-' && b.get(i + 1) == Some(&b'-') {
            while i < len && b[i] != b'\n' {
                i += 1;
            }
        } else if c == b'/' && b.get(i + 1) == Some(&b'*') {
            i += 2;
            let mut depth = 1usize;
            while i < len && depth > 0 {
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
        } else if matches!(c, b'e' | b'E') && b.get(i + 1) == Some(&b'\'') {
            i += 2;
            while i < len {
                if b[i] == b'\\' {
                    i += 2;
                } else if b[i] == b'\'' {
                    if b.get(i + 1) == Some(&b'\'') {
                        i += 2;
                    } else {
                        i += 1;
                        break;
                    }
                } else {
                    i += 1;
                }
            }
            after_dot = false;
        } else if c == b'\'' || c == b'"' {
            let q = c;
            i += 1;
            while i < len {
                if b[i] == q {
                    if b.get(i + 1) == Some(&q) {
                        i += 2;
                    } else {
                        i += 1;
                        break;
                    }
                } else {
                    i += 1;
                }
            }
            after_dot = false;
        } else if c == b'$' && (i == 0 || !is_word(b[i - 1])) && b.get(i + 1).is_some_and(|n| !n.is_ascii_digit()) {
            let mut j = i + 1;
            while j < len && (b[j].is_ascii_alphanumeric() || b[j] == b'_' || b[j] >= 0x80) {
                j += 1;
            }
            if j < len && b[j] == b'$' {
                let tag = &sql[i..=j];
                i = match sql[j + 1..].find(tag) {
                    Some(end) => j + 1 + end + tag.len(),
                    None => len,
                };
            } else {
                i += 1;
            }
            after_dot = false;
        } else if c.is_ascii_alphabetic() || c == b'_' || c >= 0x80 {
            let start = i;
            while i < len && is_word(b[i]) {
                i += 1;
            }
            if !after_dot && sql[start..i].eq_ignore_ascii_case(keyword) {
                return true;
            }
            after_dot = false;
        } else if c.is_ascii_whitespace() {
            i += 1;
        } else {
            after_dot = c == b'.';
            i += 1;
        }
    }
    false
}

/// An index as the scan check needs it.
struct IndexInfo {
    table: String,
    /// The first key column when the index is a b-tree on a plain column: a b-tree serves a
    /// predicate well only through its first column.
    lead: Option<String>,
    /// True when the index is partial (`CREATE INDEX ... WHERE ...`): PostgreSQL only picks a
    /// partial index when the query's predicate implies the index predicate, so an `Index Scan`
    /// with no extra `Index Cond` is already bounded by the partial predicate.
    partial: bool,
    /// The partial index predicate expression (`pg_get_expr(indpred, indrelid)`), when partial.
    pred: Option<String>,
    /// The table's primary key.
    primary: bool,
}

fn is_subplan(node: &Json) -> bool {
    matches!(node.get("Parent Relationship").and_then(Json::as_str), Some("InitPlan" | "SubPlan"))
}

fn split_plans<'a>(node: &'a Json, subplans: &mut Vec<&'a Json>) -> Vec<&'a Json> {
    let mut main = Vec::new();
    if let Some(Json::Arr(list)) = node.get("Plans") {
        for child in list {
            if is_subplan(child) {
                subplans.push(child);
            } else {
                main.push(child);
            }
        }
    }
    main
}

/// True when an `Index Scan`, `Index Only Scan`, or `Bitmap Index Scan` node is bounded by an
/// index condition on its leading key (or by its partial index predicate when allowed).
fn index_node_bounded(node: &Json, indexes: &HashMap<String, IndexInfo>, allow_partial_without_cond: bool) -> bool {
    let index = node.get("Index Name").and_then(Json::as_str).unwrap_or("");
    let info = indexes.get(index);
    match (node.get("Index Cond").and_then(Json::as_str), info.and_then(|i| i.lead.as_deref())) {
        (None, _) => allow_partial_without_cond && info.is_some_and(|i| i.partial),
        (Some(cond), Some(lead)) => mentions(cond, lead) || info.and_then(|i| i.pred.as_deref()).is_some_and(|p| mentions(p, lead)),
        (Some(_), None) => true,
    }
}

/// Whether a plan reads no more rows than it returns: the newest rows (`ORDER BY id DESC LIMIT n`)
/// read off the end of an index with no filter on them, and for each of them other tables by
/// primary key or by `LEFT JOIN`. Any `InitPlan`/`SubPlan` children attached along the spine are
/// appended to `subplans` so the caller still inspects them for table scans. The same rule for
/// SQLite's plans, with what it does not tell apart, is `sql::ends_at_limit`.
fn ends_at_limit<'a>(root: &'a Json, indexes: &HashMap<String, IndexInfo>, subplans: &mut Vec<&'a Json>) -> bool {
    fn text<'b>(node: &'b Json, key: &str) -> &'b str {
        node.get(key).and_then(Json::as_str).unwrap_or("")
    }
    let walks_an_index = |node: &Json| matches!(text(node, "Node Type"), "Index Scan" | "Index Only Scan");
    if text(root, "Node Type") != "Limit" {
        return false;
    }
    let root_main = split_plans(root, subplans);
    let [mut node] = *root_main.as_slice() else { return false };
    loop {
        let main = split_plans(node, subplans);
        match *main.as_slice() {
            [child] if text(node, "Node Type") == "Incremental Sort" && node.get("Filter").is_none() => {
                node = child;
            }
            [outer, inner] => {
                if text(node, "Node Type") != "Nested Loop" || node.get("Join Filter").is_some() || node.get("Filter").is_some() {
                    return false;
                }
                let looked_up = if text(inner, "Node Type") == "Memoize" {
                    let cached = split_plans(inner, subplans);
                    let [c] = *cached.as_slice() else { return false };
                    c
                } else {
                    inner
                };
                let ok = match text(node, "Join Type") {
                    "Left" => {
                        if walks_an_index(looked_up) {
                            split_plans(looked_up, subplans).is_empty() && index_node_bounded(looked_up, indexes, true)
                        } else if text(looked_up, "Node Type") == "Bitmap Heap Scan" {
                            let bmp_children = split_plans(looked_up, subplans);
                            match *bmp_children.as_slice() {
                                [bmp] if text(bmp, "Node Type") == "Bitmap Index Scan" => {
                                    split_plans(bmp, subplans).is_empty() && index_node_bounded(bmp, indexes, true)
                                }
                                _ => false,
                            }
                        } else {
                            false
                        }
                    }
                    "Inner" => {
                        let index = indexes.get(text(looked_up, "Index Name"));
                        walks_an_index(looked_up)
                            && split_plans(looked_up, subplans).is_empty()
                            && looked_up.get("Filter").is_none()
                            && index.is_some_and(|i| i.primary)
                            && index_node_bounded(looked_up, indexes, false)
                    }
                    _ => false,
                };
                if !ok {
                    return false;
                }
                node = outer;
            }
            [] => return walks_an_index(node) && node.get("Filter").is_none() && node.get("Index Cond").is_none(),
            _ => return false,
        }
    }
}

/// Walk a plan (EXPLAIN's JSON) and collect `(table, why)` for every node that reads a whole
/// table or a whole index.
fn scans(node: &Json, indexes: &HashMap<String, IndexInfo>, under_limit: bool, allow_limit_stop: bool, out: &mut Vec<(String, String)>) {
    let text = |key: &str| node.get(key).and_then(Json::as_str).unwrap_or("");
    let kind = text("Node Type");
    if kind == "Limit" && allow_limit_stop {
        let mut subplans = Vec::new();
        if ends_at_limit(node, indexes, &mut subplans) {
            for sp in subplans {
                scans(sp, indexes, false, allow_limit_stop, out);
            }
            return;
        }
    }
    match kind {
        "Seq Scan" => out.push((text("Relation Name").to_string(), "Seq Scan".to_string())),
        "Index Scan" | "Index Only Scan" | "Bitmap Index Scan" => {
            let index = text("Index Name");
            let info = indexes.get(index);
            let table = match text("Relation Name") {
                "" => info.map(|i| i.table.clone()).unwrap_or_default(),
                t => t.to_string(),
            };
            let is_partial = info.is_some_and(|i| i.partial);
            // Index-ordered KNN (`ORDER BY embedding <=> $1 LIMIT N` on HNSW/IVFFlat, or
            // `ORDER BY name <-> $1 LIMIT N` on GiST/pg_trgm) has no `Index Cond`, only
            // `Order By`, and terminates after `LIMIT` rows.
            let is_knn_limit = under_limit && matches!(kind, "Index Scan" | "Index Only Scan") && node.get("Order By").and_then(Json::as_str).is_some();
            match (node.get("Index Cond").and_then(Json::as_str), info.and_then(|i| i.lead.as_deref())) {
                (None, _) if !is_partial && !is_knn_limit => out.push((table, format!("{kind} over the whole of index {index}"))),
                (Some(cond), Some(lead)) if !mentions(cond, lead) && !info.and_then(|i| i.pred.as_deref()).is_some_and(|p| mentions(p, lead)) => {
                    out.push((table, format!("{kind} on index {index}, whose first column `{lead}` the query does not constrain")))
                }
                _ => {}
            }
        }
        _ => {}
    }
    let child_limit = match kind {
        "Limit" => true,
        // Blocking nodes read their entire child before passing rows up to a Limit above them.
        "Sort" | "Hash" | "Aggregate" | "GroupAggregate" | "HashAggregate" | "Unique" | "WindowAgg" | "SetOp" | "Materialize" => false,
        _ => under_limit,
    };
    if let Some(Json::Arr(children)) = node.get("Plans") {
        for c in children {
            let c_limit = if is_subplan(c) { false } else { child_limit };
            scans(c, indexes, c_limit, allow_limit_stop, out);
        }
    }
}

/// How a PostgreSQL type reaches a script (see the value table in docs/how-it-works.md).
fn col_ty(oid: u32) -> Option<Ty> {
    match oid {
        20 | 21 | 23 | 26 => Some(Ty::Int),
        FLOAT4 | FLOAT8 | NUMERIC => Some(Ty::Float),
        16 => Some(Ty::Bool),
        25 | 1042 | 1043 | 19 => Some(Ty::Text),
        DATE => Some(Ty::Date),
        TIMESTAMP | TIMESTAMPTZ => Some(Ty::DateTime),
        UUID => Some(Ty::Uuid),
        JSON | JSONB => Some(Ty::Json),
        _ => None,
    }
}

const FLOAT4: u32 = 700;
const FLOAT8: u32 = 701;
const DATE: u32 = 1082;
const TIMESTAMP: u32 = 1114;
const TIMESTAMPTZ: u32 = 1184;
const UUID: u32 = 2950;
const JSON: u32 = 114;
const JSONB: u32 = 3802;

/// Whether a result that arrives as `arrives` may be declared `decl`. Types that travel
/// as text or numbers may also be read as `text` for backwards compatibility.
fn declared_ok(arrives: Ty, decl: Ty) -> bool {
    arrives == decl || (matches!(arrives, Ty::Date | Ty::DateTime | Ty::Uuid | Ty::Json | Ty::Float) && decl == Ty::Text)
}

const NUMERIC: u32 = 1700;

/// What the driver hands back for a result column of this type, whatever value it holds.
/// `None` for a numeric that the query computes: the driver hands that back as an integer
/// when the value is whole and fits 64 bits and as text otherwise, so neither `int` nor
/// `text` is true of every value, and a script cannot be allowed to read it as either.
/// (A numeric that is a table's own column can be read as `float` or `text`.)
fn arrives_as(oid: u32, computed: bool) -> Option<Ty> {
    if oid == NUMERIC && computed {
        return None;
    }
    match col_ty(oid) {
        Some(t) => Some(t),
        None => Some(Ty::Text),
    }
}

/// What to do about a computed numeric, for a diagnostic.
fn numeric_fix(what: &str) -> String {
    format!(
        "cast it in the SQL to what the script should read: `(...)::bigint` for a whole number (SUM over integer columns; a fraction is rounded, and a value beyond 64 bits is a database error instead of a wrong number), `(...)::double precision` for a float, or `(...)::text` to keep every digit. Then declare {what} as \"int\", \"float\" or \"text\" to match"
    )
}

/// Whether a value declared as `decl` may be given for a parameter of this type.
fn param_ok(decl: Ty, oid: u32) -> bool {
    match oid {
        20 | 21 | 23 | 26 => decl == Ty::Int,
        16 => decl == Ty::Bool,
        // Numbers with a fraction take a float, an integer, or their text form.
        NUMERIC | FLOAT4 | FLOAT8 => matches!(decl, Ty::Float | Ty::Int | Ty::Text),
        DATE => decl == Ty::Date || decl == Ty::Text,
        TIMESTAMP | TIMESTAMPTZ => decl == Ty::DateTime || decl == Ty::Text,
        UUID => decl == Ty::Uuid || decl == Ty::Text,
        JSON | JSONB => decl == Ty::Json || decl == Ty::Text,
        _ => decl == Ty::Text,
    }
}

// ---------------------------------------------------------------------------------------
// The checker: one connection, the schema loaded, the catalog read
// ---------------------------------------------------------------------------------------

struct RelCol {
    num: i16,
    name: String,
    ty_name: String,
    notnull: bool,
}

struct Rel {
    name: String,
    cols: Vec<RelCol>,
}

struct Checker {
    conn: PgConn,
    /// The app's tables and views (and the runtime's), by OID.
    rels: HashMap<u32, Rel>,
    /// Declared materialized views (`relkind = 'm'`) in the app schema.
    matviews: BTreeSet<String>,
    indexes: HashMap<String, IndexInfo>,
    types: Option<HashMap<u32, String>>,
}

/// What stops the check before any query is looked at: `(file, message, fix)`.
type Stop = (&'static str, String, String);

/// Standard safe PostgreSQL extensions that `kumi check` / `kumi test` can auto-install into
/// `kumi_ext` on Kumi's local PostgreSQL cluster when `schema.sql` declares `CREATE EXTENSION`.
const SAFE_EXTENSIONS: &[&str] = &["unaccent", "pg_trgm", "vector", "citext", "btree_gin", "btree_gist", "pgcrypto", "uuid-ossp"];

/// Pre-install any `SAFE_EXTENSIONS` requested in `schema.sql` into `kumi_ext` on Kumi's local
/// cluster, or report an actionable install hint when the extension package is not installed on
/// this PostgreSQL server.
fn ensure_extensions(schema_sql: &str) -> Result<(), Stop> {
    let exts = kumi_rt::postgres::declared_extensions(schema_sql);
    if exts.is_empty() {
        return Ok(());
    }
    let Ok(mut admin) = connect() else {
        return Ok(());
    };
    for ext in exts {
        let already = admin.query("SELECT 1 FROM pg_extension WHERE extname = ?1", &[Val::from(ext.as_str())]).is_ok_and(|r| !r.is_empty());
        if already {
            continue;
        }
        if !SAFE_EXTENSIONS.contains(&ext.as_str()) {
            continue;
        }
        let avail = admin.query("SELECT 1 FROM pg_available_extensions WHERE name = ?1", &[Val::from(ext.as_str())]).is_ok_and(|r| !r.is_empty());
        if !avail {
            let hint = if ext == "vector" {
                "install pgvector (`brew install pgvector` on macOS, or `sudo apt install postgresql-17-pgvector` on Ubuntu/Debian), or set KUMI_TEST_PG to a PostgreSQL server with pgvector"
            } else {
                "install the PostgreSQL contrib/extension package for this server, or set KUMI_TEST_PG to a PostgreSQL server that has it"
            };
            return Err(("schema.sql", format!("extension `{ext}` is not installed on this PostgreSQL server"), hint.to_string()));
        }
        let _ = admin.batch("CREATE SCHEMA IF NOT EXISTS kumi_ext; GRANT USAGE ON SCHEMA kumi_ext TO PUBLIC");
        if let Err(e) = admin.batch(&format!("CREATE EXTENSION IF NOT EXISTS {} SCHEMA kumi_ext", ident(&ext)))
            && !plain(&e).contains("already exists")
        {
            return Err((
                "schema.sql",
                format!("could not install PostgreSQL extension `{ext}`: {}", plain(&e)),
                "install the extension on your PostgreSQL server or check its permissions".to_string(),
            ));
        }
    }
    Ok(())
}

impl Checker {
    fn open(schema_sql: &str) -> Result<Checker, Stop> {
        let stop = |p: Problem| ("kumi.toml", p.msg, p.fix);
        // `schema.sql`, the seed and every query are the app's: all of the check runs signed in
        // as the app's role, and the schema it loads belongs to that role (its name says so).
        ensure_extensions(schema_sql)?;
        let signed_in = work().map_err(stop)?;
        let mut conn = signed_in.connect().map_err(stop)?;
        let system = kumi_rt::sysschema::system_schema(kumi_rt::db::Dialect::Postgres);
        let name = format!("kumi_check_{}", &sha(&format!("{system}\0{schema_sql}\0{}", signed_in.cfg.user))[..16]);
        let search_path = kumi_rt::postgres::ext_search_path(&mut conn, &name);
        let effective_schema = kumi_rt::postgres::strip_installed_extensions(&mut conn, schema_sql);
        let db = |e: DbError| {
            (
                "kumi.toml",
                format!("the PostgreSQL server refused a step of the check: {}", plain(&e)),
                "the database user needs the right to create schemas in that database".to_string(),
            )
        };
        if conn.query("SELECT 1 FROM pg_namespace WHERE nspname = ?1", &[Val::from(name.as_str())]).map_err(db)?.is_empty() {
            // Created and loaded in one transaction: another process sees all of it or nothing.
            let loaded = (|| -> Result<(), Stop> {
                conn.batch(&format!(
                    "BEGIN; {}; SET LOCAL search_path TO {search_path}; SET LOCAL client_min_messages = warning",
                    kumi_rt::postgres::create_schema(&name),
                ))
                .map_err(db)?;
                conn.batch(&system).map_err(db)?;
                conn.batch(&effective_schema).map_err(|e| {
                    (
                        "schema.sql",
                        format!("does not load: {}", plain(&e)),
                        "fix schema.sql; it is PostgreSQL's dialect that an app with database = \"postgres\" writes".to_string(),
                    )
                })?;
                conn.batch(
                    "DO $kumi_av$ DECLARE r record; BEGIN \
                     FOR r IN SELECT oid::regclass AS tbl FROM pg_class \
                              WHERE relnamespace = current_schema()::regnamespace AND relkind = 'r' \
                     LOOP EXECUTE format('ALTER TABLE %s SET (autovacuum_enabled = false)', r.tbl); END LOOP; \
                     FOR r IN SELECT oid::regclass AS mv FROM pg_class \
                              WHERE relnamespace = current_schema()::regnamespace AND relkind = 'm' AND NOT relispopulated ORDER BY oid \
                     LOOP EXECUTE format('REFRESH MATERIALIZED VIEW %s', r.mv); END LOOP; \
                     END $kumi_av$",
                )
                .map_err(db)?;
                conn.batch("COMMIT").map_err(db)
            })();
            if let Err(e) = loaded {
                let _ = conn.batch("ROLLBACK");
                // Losing the race to create it is as good as winning.
                if !e.1.contains("already exists")
                    || conn.query("SELECT 1 FROM pg_namespace WHERE nspname = ?1", &[Val::from(name.as_str())]).map_err(db)?.is_empty()
                {
                    return Err(e);
                }
            } else if let Ok(mut admin) = connect() {
                // Housekeeping, as kumi itself: the schemas of every app count.
                prune(&mut admin, &name);
            }
        }
        // Keep the check schema in PostgreSQL's fresh "never analyzed" state (`relpages = 0,
        // reltuples = -1`) so cold and warm runs always produce identical generic plans instead
        // of drifting once autovacuum or rolled-back seed inserts zero out `reltuples = 0`.
        if let Ok(mut admin) = connect() {
            let _ = admin.exec(
                "UPDATE pg_class \
                 SET relpages = 0, reltuples = -1 \
                 WHERE relnamespace = (SELECT oid FROM pg_namespace WHERE nspname = ?1) \
                   AND relkind IN ('r', 'i', 'p', 'I', 'm')",
                &[Val::from(name.as_str())],
            );
        }
        // The dumps this session asks for would otherwise also fill the server's log.
        let _ = conn.batch("SET log_min_messages = fatal");
        conn.batch(&format!(
            "SET search_path TO {search_path}; SET enable_seqscan = off; SET debug_pretty_print = off; SET debug_print_rewritten = on; SET client_min_messages = log",
        ))
        .map_err(db)?;
        // The generic plan of a statement, as JSON: what the scan check reads.
        conn.batch(
            "CREATE FUNCTION pg_temp.kumi_explain(q text) RETURNS SETOF json LANGUAGE plpgsql AS $f$ BEGIN RETURN QUERY EXECUTE 'EXPLAIN (GENERIC_PLAN, FORMAT JSON) ' || q; END $f$",
        )
        .map_err(db)?;
        let mut rels: HashMap<u32, Rel> = HashMap::new();
        let mut matviews: BTreeSet<String> = BTreeSet::new();
        let rows = conn
            .query(
                "SELECT c.oid, c.relname::text, a.attnum, a.attname::text, a.atttypid, format_type(a.atttypid, a.atttypmod), a.attnotnull, c.relkind::text \
                 FROM pg_class c JOIN pg_attribute a ON a.attrelid = c.oid \
                 WHERE c.relnamespace = (SELECT oid FROM pg_namespace WHERE nspname = ?1) AND c.relkind IN ('r', 'v', 'm', 'p') AND a.attnum > 0 AND NOT a.attisdropped \
                 ORDER BY c.oid, a.attnum",
                &[Val::from(name.as_str())],
            )
            .map_err(db)?;
        for r in &rows {
            let rel_name = text_at(r, 1);
            if text_at(r, 7) == "m" {
                matviews.insert(rel_name.clone());
            }
            let rel = rels.entry(int_at(r, 0) as u32).or_insert_with(|| Rel { name: rel_name, cols: Vec::new() });
            rel.cols.push(RelCol { num: int_at(r, 2) as i16, name: text_at(r, 3), ty_name: text_at(r, 5), notnull: int_at(r, 6) != 0 });
        }
        let mut indexes = HashMap::new();
        let rows = conn
            .query(
                "SELECT i.relname::text, t.relname::text, CASE WHEN m.amname = 'btree' THEN a.attname::text END, CASE WHEN x.indpred IS NOT NULL THEN 1 ELSE 0 END, CASE WHEN x.indisprimary THEN 1 ELSE 0 END, COALESCE(pg_get_expr(x.indpred, x.indrelid), '')::text \
                 FROM pg_index x JOIN pg_class i ON i.oid = x.indexrelid JOIN pg_class t ON t.oid = x.indrelid JOIN pg_am m ON m.oid = i.relam \
                 LEFT JOIN pg_attribute a ON a.attrelid = x.indrelid AND a.attnum = x.indkey[0] \
                 WHERE i.relnamespace = (SELECT oid FROM pg_namespace WHERE nspname = ?1)",
                &[Val::from(name.as_str())],
            )
            .map_err(db)?;
        for r in &rows {
            indexes.insert(
                text_at(r, 0),
                IndexInfo {
                    table: text_at(r, 1),
                    lead: Some(text_at(r, 2)).filter(|l| !l.is_empty()),
                    partial: int_at(r, 3) != 0,
                    pred: Some(text_at(r, 5)).filter(|p| !p.is_empty()),
                    primary: int_at(r, 4) != 0,
                },
            );
        }
        Ok(Checker { conn, rels, matviews, indexes, types: None })
    }

    /// Load the seed file into the checked schema, inside a transaction that is rolled back:
    /// the ids it gave its rows, or the first statement PostgreSQL refused. A new database
    /// gets its seed the same way, in the transaction that creates its tables.
    fn seed(&mut self, sql: &str) -> Result<Vec<i64>, crate::seed::Failure> {
        use crate::seed::{Failure, IDS_PER_TABLE, begins};
        let expanded = kumi_rt::time::expand_seed_clock(sql, kumi_rt::run::now_ms());
        let stmts = crate::migrate::pg_statements(&expanded);
        let outside = |e: DbError| Failure { at: 0, begins: String::new(), msg: plain(&e) };
        // The trees this session prints for the query checks are not wanted for every row.
        self.conn.batch("BEGIN; SET LOCAL debug_print_rewritten = off; SET LOCAL client_min_messages = warning").map_err(outside)?;
        let loaded = (|| {
            for (n, text) in stmts.iter().enumerate() {
                let fail = |msg: String| Failure { at: n + 1, begins: begins(text), msg };
                // Inside a transaction these do not fail by themselves: one would end it early.
                let first = text.split(|c: char| !c.is_ascii_alphabetic()).find(|w| !w.is_empty()).unwrap_or("").to_ascii_uppercase();
                if ["BEGIN", "START", "COMMIT", "END", "ROLLBACK", "ABORT", "SAVEPOINT", "RELEASE", "PREPARE"].contains(&first.as_str()) {
                    return Err(fail("the seed may not start or end a transaction".to_string()));
                }
                self.conn.batch(text).map_err(|e| fail(plain(&e)))?;
            }
            // Constraints that are checked late speak up at commit: ask them now.
            self.conn.batch("SET CONSTRAINTS ALL IMMEDIATE").map_err(|e| Failure {
                at: stmts.len().max(1),
                begins: "(a constraint that is checked when the seed is committed)".to_string(),
                msg: plain(&e),
            })?;
            let keys = self
                .conn
                .query(
                    "SELECT format('SELECT %I::bigint FROM %s ORDER BY 1 LIMIT ', a.attname, c.oid::regclass) \
                     FROM pg_index x JOIN pg_class c ON c.oid = x.indrelid JOIN pg_attribute a ON a.attrelid = c.oid AND a.attnum = x.indkey[0] \
                     WHERE x.indisprimary AND x.indnatts = 1 AND a.atttypid IN (20, 21, 23) AND c.relkind = 'r' \
                       AND c.relnamespace = current_schema()::regnamespace AND c.relname NOT LIKE 'kumi\\_%' ORDER BY c.relname",
                    &[],
                )
                .map_err(outside)?;
            let mut per_table = Vec::new();
            for k in &keys {
                let rows = self.conn.query(&format!("{}{IDS_PER_TABLE}", text_at(k, 0)), &[]).map_err(outside)?;
                per_table.push(rows.iter().map(|r| int_at(r, 0)).collect());
            }
            Ok(crate::seed::pool(per_table))
        })();
        let _ = self.conn.batch("ROLLBACK");
        loaded
    }

    /// The app's own tables and views with their columns.
    fn tables(&self) -> BTreeMap<String, Vec<String>> {
        self.rels.values().map(|r| (r.name.clone(), r.cols.iter().map(|c| c.name.clone()).collect())).collect()
    }

    fn type_name(&mut self, oid: u32) -> String {
        if self.types.is_none() {
            let rows = self.conn.query("SELECT oid, format_type(oid, NULL) FROM pg_type", &[]).unwrap_or_default();
            self.types = Some(rows.iter().map(|r| (int_at(r, 0) as u32, text_at(r, 1))).collect());
        }
        self.types.as_ref().and_then(|t| t.get(&oid).cloned()).unwrap_or_else(|| format!("type {oid}"))
    }

    /// Parse a statement and read what the server says about it.
    fn look(&mut self, sql: &str) -> Result<(Described, Tree), String> {
        let d = self.conn.describe(sql).map_err(|e| {
            let mut msg = plain(&e);
            match kumi_rt::postgres::sqlstate(&e) {
                Some("42P18" | "42P08") => msg.push_str(". Cast the parameter where it is used, for example :name::bigint, :name::text or :name::boolean"),
                Some("42601") if msg.contains("multiple commands") => msg = "a query holds one statement; this one holds several".to_string(),
                _ => {}
            }
            msg
        })?;
        // The server wraps the dump at 78 columns, putting a line break where a space was.
        let tree = d.notices.iter().find(|(m, _)| m.starts_with("rewritten parse tree")).and_then(|(_, detail)| read_tree(&detail.replace('\n', " ")));
        match tree {
            Some(t) => Ok((d, t)),
            None => Err("the server did not report which tables the statement uses. `kumi check` reads that from debug_print_rewritten, which this server or this database user does not provide".to_string()),
        }
    }

    /// Where a table OID outside the app's schema points, for a message.
    fn foreign_name(&mut self, oid: u32) -> String {
        let found = self.conn.query(
            "SELECT n.nspname::text || '.' || c.relname::text FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace WHERE c.oid = ?1",
            &[Val::Int(oid as i64)],
        );
        found.ok().and_then(|r| r.first().map(|r| text_at(r, 0))).unwrap_or_else(|| format!("relation {oid}"))
    }

    /// A check query (invariant, example db check): read-only, one column, no parameters.
    fn check_select(&mut self, sql: &str) -> Result<(), String> {
        let (d, tree) = self.look(sql)?;
        if tree.utility || tree.perms.iter().any(|(_, p)| p & (ACL_INSERT | ACL_UPDATE | ACL_DELETE) != 0) {
            return Err("must be a SELECT".into());
        }
        if d.cols.len() != 1 {
            return Err("must return exactly one column".into());
        }
        if !d.params.is_empty() {
            return Err("takes no parameters".into());
        }
        Ok(())
    }

    /// The counterpart of `sql::Describer::describe`: fill in what the statement is and does,
    /// and report what is wrong with it.
    fn describe(&mut self, q: &mut Query, file: &str, d: &mut Diags) {
        let ctx = q.diag_ctx();
        let (mut positional, order, misused) = crate::sql::rewrite_postgres(q);
        if crate::sql::list_misused(&ctx, &misused, file, d) {
            return;
        }
        for (a, _, _) in &q.args {
            if !order.contains(a) {
                d.fix(
                    "E102",
                    file,
                    format!("{ctx}: argument `{a}` is declared but the SQL never uses :{a}"),
                    format!("remove `{a}` from args, or use :{a} in the SQL"),
                );
            }
        }
        for o in &order {
            if !q.args.iter().any(|(a, _, _)| a == o) {
                d.fix("E102", file, format!("{ctx}: the SQL uses :{o}, which is not declared"), format!("add {o} = \"int\" (or \"text\", \"bool\") to args"));
            }
        }
        check_conflicting_param_casts(&q.sql, &ctx, file, d);
        let (mut described, mut tree) = match self.look(&positional) {
            Ok(x) => x,
            Err(msg) => {
                // For a wrong column or table name, list what exists.
                let tables = self.tables();
                let lower = positional.to_ascii_lowercase();
                let mentioned: Vec<String> = tables
                    .iter()
                    .filter(|(t, _)| !t.starts_with("kumi_") && lower.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_')).any(|w| w == t.as_str()))
                    .map(|(t, cols)| format!("{t}({})", cols.join(", ")))
                    .collect();
                if msg.contains("column") && msg.contains("does not exist") && !mentioned.is_empty() {
                    d.fix("E101", file, format!("{ctx}: {msg}"), format!("columns: {}", mentioned.join("; ")));
                } else if msg.contains("relation") && msg.contains("does not exist") {
                    d.fix(
                        "E101",
                        file,
                        format!("{ctx}: {msg}"),
                        format!("tables: {}", tables.keys().filter(|t| !t.starts_with("kumi_")).cloned().collect::<Vec<_>>().join(", ")),
                    );
                } else if msg.contains("UNION/INTERSECT/EXCEPT ORDER BY") || msg.contains("missing FROM-clause entry") && lower.contains("union") {
                    d.fix("E101", file, format!("{ctx}: {msg}"), crate::sql::UNION_ORDER);
                } else {
                    d.err("E101", file, format!("{ctx}: {msg}"));
                }
                return;
            }
        };
        // Kumi `int` arguments are 64-bit (`i64`), but PostgreSQL infers `int4` (OID 23) when a
        // parameter sits beside a small integer literal (`NULLIF(:until_ms, 0)`, `:now - 60000`,
        // `(:site = 0 OR ...)`), which fails at run time with SQLSTATE 22003 for timestamps or
        // large values. Upgrade those uncast slots to `CAST(?N AS bigint)` whenever PostgreSQL
        // accepts the widened plan cleanly.
        let narrow_ints: Vec<usize> = described
            .params
            .iter()
            .enumerate()
            .filter_map(|(i, &oid)| {
                if oid != 23 {
                    return None;
                }
                let (a, ty, _) = order.get(i).and_then(|name| q.args.iter().find(|(a, _, _)| a == name))?;
                if *ty == Ty::Int && !q.lists.contains(a) { Some(i + 1) } else { None }
            })
            .collect();
        if !narrow_ints.is_empty() {
            let upgraded = cast_narrow_ints(&positional, &narrow_ints);
            if upgraded != positional
                && let Ok((d2, t2)) = self.look(&upgraded)
                && d2.params.len() == described.params.len()
            {
                positional = upgraded;
                described = d2;
                tree = t2;
            } else if narrow_ints.len() > 1 {
                // One slot may sit in an int4-only function (like `left(text, integer)`) while
                // another sits in `NULLIF(:until_ms, 0)`: widen each compatible slot individually.
                for slot in narrow_ints {
                    let cand = cast_narrow_ints(&positional, &[slot]);
                    if cand != positional
                        && let Ok((d2, t2)) = self.look(&cand)
                        && d2.params.len() == described.params.len()
                    {
                        positional = cand;
                        described = d2;
                        tree = t2;
                    }
                }
            }
        }
        if tree.utility {
            if let Some(mv) = parse_refresh_matview(&positional) {
                if !self.matviews.contains(&mv) {
                    let known: Vec<&str> = self.matviews.iter().map(String::as_str).collect();
                    let fix = if known.is_empty() {
                        "declare a `CREATE MATERIALIZED VIEW ...` in schema.sql first".to_string()
                    } else {
                        format!("materialized views in schema.sql: {}", known.join(", "))
                    };
                    d.fix("E101", file, format!("{ctx}: `{mv}` is not a materialized view in schema.sql"), fix);
                    return;
                }
                if !matches!(q.returns, Returns::Exec) {
                    d.fix("E107", file, format!("{ctx}: REFRESH MATERIALIZED VIEW returns no rows"), "set returns = \"exec\"");
                    return;
                }
                q.positional = positional;
                q.order = order;
                q.cols = Vec::new();
                q.reads = BTreeSet::new();
                q.writes = BTreeSet::from([mv]);
                return;
            }
            let what = positional.split(|c: char| !c.is_ascii_alphabetic()).find(|w| !w.is_empty()).unwrap_or("this statement").to_ascii_uppercase();
            d.fix(
                "E101",
                file,
                format!("{ctx}: {what} is not allowed in a script query"),
                "queries may only SELECT, INSERT, UPDATE, DELETE, or REFRESH MATERIALIZED VIEW; schema changes belong in schema.sql",
            );
            return;
        }
        if let Some((_, name, why)) = SESSION_FUNCTIONS.iter().find(|(oid, _, _)| tree.functions.contains(oid)) {
            d.fix("E101", file, format!("{ctx}: {name}() is not allowed in a script query"), format!("remove the call: {why}"));
            return;
        }
        if tree.row_locks {
            d.fix(
                "E101",
                file,
                format!("{ctx}: FOR UPDATE and FOR SHARE are not allowed in a script query"),
                "remove the locking clause: a script that writes runs as one SERIALIZABLE transaction, which already protects what it read",
            );
            return;
        }
        let (mut reads, mut writes, mut inserts) = (BTreeSet::new(), BTreeSet::new(), false);
        for (oid, perms) in &tree.perms {
            let Some(name) = self.rels.get(oid).map(|r| r.name.clone()) else {
                let name = self.foreign_name(*oid);
                d.fix("E104", file, format!("{ctx}: `{name}` is not one of the app's tables"), "queries may only use the tables of schema.sql");
                continue;
            };
            if name.starts_with("kumi_") {
                d.fix("E104", file, format!("{ctx}: table `{name}` belongs to the runtime"), "use cx.mail and cx.jobs instead of touching kumi_ tables");
            }
            if perms & ACL_SELECT != 0 {
                reads.insert(name.clone());
            }
            if perms & (ACL_INSERT | ACL_UPDATE | ACL_DELETE) != 0 {
                writes.insert(name);
            }
            inserts |= perms & ACL_INSERT != 0;
        }
        // Arguments: what the spec declares against what PostgreSQL worked out.
        for (i, oid) in described.params.iter().enumerate() {
            let Some((a, ty, _)) = order.get(i).and_then(|name| q.args.iter().find(|(a, _, _)| a == name)) else { continue };
            // A list is cast to its array type by the rewrite itself.
            if q.lists.contains(a) {
                continue;
            }
            if !param_ok(*ty, *oid) {
                let want = match *oid {
                    20 | 21 | 23 | 26 => "int",
                    FLOAT4 | FLOAT8 | NUMERIC => "float",
                    16 => "bool",
                    DATE => "date",
                    TIMESTAMP | TIMESTAMPTZ => "datetime",
                    UUID => "uuid",
                    JSON | JSONB => "json",
                    _ => "text",
                };
                let pg = self.type_name(*oid);
                d.fix(
                    "E102",
                    file,
                    format!("{ctx}: argument `{a}` is declared \"{}\", but PostgreSQL reads :{a} as {pg}", ty.name()),
                    format!("declare {a} = \"{want}\" in args, or cast it in the SQL to what you mean (:{a}::bigint, :{a}::text, :{a}::boolean)"),
                );
            }
        }
        let outer = crate::sql::has_outer_join(&positional);
        let sides = if outer {
            let rels = &self.rels;
            crate::sql::join_sides(&positional, described.cols.len(), &|t| {
                let r = rels.values().find(|r| r.name.eq_ignore_ascii_case(t))?;
                let mut cols: Vec<&RelCol> = r.cols.iter().collect();
                cols.sort_by_key(|c| c.num);
                Some((r.name.clone(), cols.into_iter().map(|c| c.name.clone()).collect()))
            })
        } else {
            None
        };
        let mut cols = Vec::new();
        let mut seen = BTreeSet::new();
        let expressions = std::cell::LazyCell::new(|| crate::sql::coalesced(&positional));
        for (i, m) in described.cols.iter().enumerate() {
            let name = m.name.clone();
            let computed = m.table == 0;
            if let Returns::Scalar(ty, _) = &q.returns {
                match arrives_as(m.ty, computed) {
                    _ if described.cols.len() != 1 => {}
                    None => d.fix(
                        "E103",
                        file,
                        format!("{ctx}: the query returns a numeric that it computes, which may have a fraction or more than 64 bits, so a script cannot read it as it is"),
                        numeric_fix("the scalar"),
                    ),
                    Some(arrives) if !declared_ok(arrives, *ty) => {
                        let pg = self.type_name(m.ty);
                        d.fix(
                            "E103",
                            file,
                            format!("{ctx}: returns = \"scalar:{}\", but the query returns {pg}, which arrives as {}", ty.name(), arrives.name()),
                            format!("use returns = \"scalar:{}\", or cast the column in SQL (::bigint, ::text, ::boolean)", arrives.name()),
                        );
                    }
                    Some(_) => {}
                }
                seen.insert(name);
                continue;
            }
            if matches!(q.returns, Returns::Id | Returns::Exec) {
                continue;
            }
            if !is_ident(&name) {
                d.fix("E109", file, format!("{ctx}: result column `{name}` needs a plain name"), "give it an alias: ... AS total");
                continue;
            }
            if !seen.insert(name.clone()) {
                d.fix("E109", file, format!("{ctx}: two result columns are named `{name}`"), "give one of them an alias with AS");
                continue;
            }
            let origin = self.rels.get(&m.table).and_then(|r| r.cols.iter().find(|c| c.num == m.column)).map(|c| (c.notnull, c.ty_name.clone()));
            let joined = crate::sql::join_nullable(sides.as_deref(), i, self.rels.get(&m.table).map(|r| r.name.as_str()), outer);
            let Some(arrives) = arrives_as(m.ty, computed) else {
                d.fix(
                    "E103",
                    file,
                    format!("{ctx}: result column `{name}` is a numeric that the query computes, which may have a fraction or more than 64 bits, so a script cannot read it as it is"),
                    numeric_fix(&format!("`{name}` under cols")),
                );
                continue;
            };
            let col = match (q.cols_override.get(&name), origin) {
                (Some((ty, opt)), _) => {
                    if !declared_ok(arrives, *ty) {
                        let pg = self.type_name(m.ty);
                        d.fix(
                            "E103",
                            file,
                            format!("{ctx}: cols declares `{name}` as \"{}\", but the query returns {pg}, which arrives as {}", ty.name(), arrives.name()),
                            format!("declare {name} = \"{}\", or cast the column in SQL (::bigint, ::text, ::boolean)", arrives.name()),
                        );
                        continue;
                    }
                    Col { name, ty: *ty, nullable: *opt }
                }
                (None, Some((notnull, ty_name))) => match col_ty(m.ty) {
                    Some(ty) => Col { name, ty, nullable: !notnull || joined },
                    None => {
                        let fix = if ty_name.ends_with("[]") {
                            format!(
                                "for PostgreSQL arrays, convert to JSON in SQL (`to_json({name}) AS {name}`) with `cols = {{ {name} = \"json\" }}`, or cast to text (`{name}::text AS {name}`) with `cols = {{ {name} = \"text\" }}`"
                            )
                        } else {
                            format!(
                                "supported column types are SMALLINT, INTEGER, BIGINT, REAL, DOUBLE PRECISION, NUMERIC, TEXT, VARCHAR, CHAR, BOOLEAN, DATE, TIMESTAMP, TIMESTAMPTZ, UUID, JSON and JSONB; cast it in SQL (`{name}::text AS {name}`) and declare it under cols"
                            )
                        };
                        d.fix("E103", file, format!("{ctx}: column `{name}` has type {ty_name}, which Kumi does not support yet"), fix);
                        continue;
                    }
                },
                (None, None) if expressions.get(&name.to_ascii_lowercase()).is_some_and(|(_, _, ty)| *ty == arrives) => {
                    Col { name, ty: arrives, nullable: false }
                }
                (None, None) => {
                    let pg = self.type_name(m.ty);
                    d.fix(
                        "E103",
                        file,
                        format!("{ctx}: result column `{name}` is computed, so its type must be declared"),
                        format!("PostgreSQL returns {pg} there: add cols = {{ {name} = \"{}\" }} (add ? if it can be NULL)", arrives.name()),
                    );
                    continue;
                }
            };
            cols.push(col);
        }
        for k in q.cols_override.keys() {
            if !seen.contains(k) {
                d.err("E103", file, format!("{ctx}: cols names `{k}`, which the query does not return"));
            }
        }
        let n = described.cols.len();
        match &q.returns {
            Returns::Exec if n > 0 => {
                d.fix(
                    "E107",
                    file,
                    format!("{ctx}: returns no rows, but the SQL selects columns"),
                    "use returns = \"one\", \"one?\" or \"many\" (or \"id\" for an INSERT that returns its new id)",
                );
            }
            Returns::Id if !inserts => d.fix("E107", file, format!("{ctx}: returns = \"id\" needs an INSERT"), "use returns = \"exec\" for UPDATE and DELETE"),
            Returns::Id if n == 0 => {
                d.fix(
                    "E107",
                    file,
                    format!("{ctx}: returns = \"id\", but the INSERT returns nothing"),
                    "PostgreSQL has no \"last inserted id\": end the statement with RETURNING id",
                );
            }
            Returns::Id if arrives_as(described.cols[0].ty, false) != Some(Ty::Int) => {
                d.fix(
                    "E107",
                    file,
                    format!("{ctx}: returns = \"id\", but the first RETURNING column, `{}`, is not an integer", described.cols[0].name),
                    "put the id first: RETURNING id",
                );
            }
            Returns::One | Returns::OneOpt | Returns::Many if n == 0 => {
                d.fix("E107", file, format!("{ctx}: the SQL returns no columns"), "use returns = \"exec\" (rows affected) or \"id\" (new row id)");
            }
            Returns::Scalar(_, optional) if n != 1 => d.fix(
                "E107",
                file,
                format!("{ctx}: a scalar query must return exactly one column, this returns {n}"),
                format!(
                    "for a row of several columns write returns = \"{}\" (\"many\" for a list of them), or select one column",
                    if *optional { "one?" } else { "one" }
                ),
            ),
            _ => {}
        }
        if !q.allow_scan {
            // Asked through a function, so that the statement is planned with no values bound:
            // bound values are folded into the plan, and `body = NULL` needs no scan at all.
            let plan = self.conn.query("SELECT pg_temp.kumi_explain(?1)::text", &[Val::Text(kumi_rt::postgres::rewrite(&positional).into_owned())]);
            let root = plan.map_err(|e| plain(&e)).and_then(|rows| {
                let top = json::parse(&rows.first().map(|r| text_at(r, 0)).unwrap_or_default())?;
                match &top {
                    Json::Arr(list) => list.first().and_then(|t| t.get("Plan")).cloned().ok_or_else(|| "EXPLAIN returned no plan".to_string()),
                    _ => Err("EXPLAIN returned no plan".to_string()),
                }
            });
            let mut found = Vec::new();
            let has_offset = has_sql_keyword(&positional, "OFFSET");
            match &root {
                // An OFFSET reads the rows it leaves out.
                Ok(root) => scans(root, &self.indexes, false, !has_offset, &mut found),
                // Never pass a query whose plan was not seen.
                Err(e) => d.fix(
                    "E106",
                    file,
                    format!("{ctx}: could not be checked for table scans: {e}"),
                    "set allow_scan = true if a scan would be fine, and report this",
                ),
            }
            let mut told = BTreeSet::new();
            let has_opt_filter = {
                let up = positional.to_ascii_uppercase();
                up.contains("IS NULL OR") || up.contains("OR ") && up.contains("IS NULL")
            };
            for (table, why) in found {
                if self.rels.values().any(|r| r.name == table) && told.insert(table.clone()) {
                    let fix = if has_opt_filter {
                        format!(
                            "optional `(:x IS NULL OR col = :x)` filters cannot use an index under PostgreSQL's generic plan: bound the query with an indexed column or keyset cursor (`WHERE indexed_col < COALESCE(:cursor, ...) AND (...)`), dispatch focused indexed queries in body.rs, or set allow_scan = true if `{table}` stays small"
                        )
                    } else {
                        let two = match has_sql_keyword(&positional, "LIMIT") {
                            true => {
                                ". When some callers see every row and others only their own, write one query for each and choose in body.rs: no WHERE and ORDER BY <primary key> DESC LIMIT :limit alone reads no more than it returns"
                            }
                            false => "",
                        };
                        format!("add an index to schema.sql for the columns in WHERE/ORDER BY, or set allow_scan = true if `{table}` stays small{two}")
                    };
                    d.fix("E106", file, format!("{ctx}: reads every row of `{table}` ({why})"), fix);
                }
            }
        }
        q.positional = positional;
        q.order = order;
        q.cols = cols;
        q.reads = reads;
        q.writes = writes;
    }
}

/// Detect when the same `:name` parameter is explicitly cast (`:name::type`) to two different
/// PostgreSQL types in one query where the first cast is not `text`. PostgreSQL assigns one type
/// per `$N` parameter (from its first cast), so `:x::timestamptz` followed by `:x::text` silently
/// binds `$1` as `timestamptz` and formats it back in the session timezone instead of keeping the
/// original string.
fn check_conflicting_param_casts(sql: &str, ctx: &str, file: &str, d: &mut Diags) {
    let b = sql.as_bytes();
    let len = b.len();
    let mut i = 0;
    let mut casts: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let is_word = |c: u8| c.is_ascii_alphanumeric() || c == b'_';

    while i < len {
        match b[i] {
            b'-' if b.get(i + 1) == Some(&b'-') => {
                while i < len && b[i] != b'\n' {
                    i += 1;
                }
            }
            b'/' if b.get(i + 1) == Some(&b'*') => {
                i += 2;
                let mut depth = 1usize;
                while i < len && depth > 0 {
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
            b'\'' | b'"' => {
                let q = b[i];
                let esc = q == b'\'' && i > 0 && matches!(b[i - 1], b'e' | b'E') && (i < 2 || !is_word(b[i - 2]));
                i += 1;
                while i < len {
                    if esc && b[i] == b'\\' {
                        i += 2;
                    } else if b[i] == q {
                        i += 1;
                        if b.get(i) == Some(&q) {
                            i += 1;
                        } else {
                            break;
                        }
                    } else {
                        i += 1;
                    }
                }
            }
            b'$' if (i == 0 || !is_word(b[i - 1])) && b.get(i + 1).is_some_and(|c| !c.is_ascii_digit()) => {
                let mut j = i + 1;
                while j < len && is_word(b[j]) {
                    j += 1;
                }
                if j < len && b[j] == b'$' {
                    let tag = &sql[i..=j];
                    if let Some(end) = sql[j + 1..].find(tag) {
                        i = j + 1 + end + tag.len();
                        continue;
                    }
                }
                i += 1;
            }
            b':' if b.get(i + 1) == Some(&b':') => {
                i += 2;
            }
            b':' if b.get(i + 1).is_some_and(|&c| c.is_ascii_alphabetic() || c == b'_') && (i == 0 || !is_word(b[i - 1])) => {
                let ns = i + 1;
                let mut j = ns;
                while j < len && is_word(b[j]) {
                    j += 1;
                }
                let name = &sql[ns..j];
                let mut k = j;
                while k < len && b[k].is_ascii_whitespace() {
                    k += 1;
                }
                if k + 1 < len && b[k] == b':' && b[k + 1] == b':' {
                    k += 2;
                    while k < len && b[k].is_ascii_whitespace() {
                        k += 1;
                    }
                    let ts = k;
                    while k < len && is_word(b[k]) {
                        k += 1;
                    }
                    if k > ts {
                        let mut raw_ty = sql[ts..k].to_ascii_lowercase();
                        let next_word = |pos: usize| -> Option<(String, usize)> {
                            let mut p = pos;
                            while p < len && b[p].is_ascii_whitespace() {
                                p += 1;
                            }
                            let ws = p;
                            while p < len && is_word(b[p]) {
                                p += 1;
                            }
                            (p > ws).then(|| (sql[ws..p].to_ascii_lowercase(), p))
                        };
                        // Handle multi-word standard types: `timestamp/time with/without time zone`,
                        // `double precision`, `character varying`.
                        if let Some((w1, p1)) = next_word(k) {
                            if (raw_ty == "timestamp" || raw_ty == "time")
                                && (w1 == "with" || w1 == "without")
                                && let Some((w2, p2)) = next_word(p1)
                                && w2 == "time"
                                && let Some((w3, p3)) = next_word(p2)
                                && w3 == "zone"
                            {
                                raw_ty = match (raw_ty.as_str(), w1.as_str()) {
                                    ("timestamp", "with") => "timestamptz".to_string(),
                                    ("timestamp", "without") => "timestamp".to_string(),
                                    ("time", "with") => "timetz".to_string(),
                                    _ => "time".to_string(),
                                };
                                k = p3;
                            } else if raw_ty == "double" && w1 == "precision" {
                                raw_ty = "float8".to_string();
                                k = p1;
                            } else if raw_ty == "character" && w1 == "varying" {
                                raw_ty = "text".to_string();
                                k = p1;
                            }
                        }
                        // Skip optional type modifier such as `(50)` or `(10, 2)` before checking `[]`.
                        let mut m = k;
                        while m < len && b[m].is_ascii_whitespace() {
                            m += 1;
                        }
                        if m < len && b[m] == b'(' {
                            let mut depth = 1usize;
                            m += 1;
                            while m < len && depth > 0 {
                                match b[m] {
                                    b'(' => depth += 1,
                                    b')' => depth -= 1,
                                    _ => {}
                                }
                                m += 1;
                            }
                            k = m;
                        }
                        // Preserve array brackets (`text[]`, `bigint[]`, `uuid[]`).
                        let mut array_suffix = String::new();
                        loop {
                            let mut m = k;
                            while m < len && b[m].is_ascii_whitespace() {
                                m += 1;
                            }
                            if m + 1 < len && b[m] == b'[' && b[m + 1] == b']' {
                                array_suffix.push_str("[]");
                                k = m + 2;
                            } else {
                                break;
                            }
                        }
                        let norm = match raw_ty.as_str() {
                            "integer" | "int4" => "int",
                            "int8" => "bigint",
                            "int2" => "smallint",
                            "bool" => "boolean",
                            "varchar" | "bpchar" | "char" | "character" => "text",
                            "float4" => "real",
                            "float8" => "double precision",
                            other => other,
                        };
                        casts.entry(name.to_string()).or_default().push(format!("{norm}{array_suffix}"));
                    }
                }
                i = j;
            }
            _ => i += 1,
        }
    }

    for (name, list) in casts {
        let Some(first) = list.first() else { continue };
        if first == "text" {
            // Binding as `text` first preserves the original string; later casts like `::timestamptz`
            // parse from that text cleanly without altering the parameter's value.
            continue;
        }
        if let Some(other) = list.iter().skip(1).find(|t| *t != first) {
            d.fix(
                "E102",
                file,
                format!(
                    "{ctx}: argument `:{name}` is cast to both `{first}` and `{other}`, which PostgreSQL binds as one parameter type (`{first}` wins and converts `{other}`)"
                ),
                format!("pass a second argument for the `{other}` value, or cast `:{name}::text` first so PostgreSQL binds the parameter as text"),
            );
        }
    }
}

/// Parse a single `REFRESH MATERIALIZED VIEW [CONCURRENTLY] [public.]<name> [WITH [NO] DATA]`
/// statement and return the target view name (folded as PostgreSQL folds unquoted identifiers).
fn parse_refresh_matview(sql: &str) -> Option<String> {
    let trimmed = sql.trim().trim_end_matches(';').trim();
    if trimmed.contains(';') {
        return None;
    }
    let mut toks: Vec<(String, bool)> = Vec::new();
    let bytes = trimmed.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len() {
            break;
        }
        if bytes[i] == b'"' {
            i += 1;
            let mut s = String::new();
            let mut closed = false;
            while i < bytes.len() {
                if bytes[i] == b'"' {
                    if bytes.get(i + 1) == Some(&b'"') {
                        s.push('"');
                        i += 2;
                    } else {
                        i += 1;
                        closed = true;
                        break;
                    }
                } else {
                    let ch = trimmed[i..].chars().next()?;
                    s.push(ch);
                    i += ch.len_utf8();
                }
            }
            if !closed || s.is_empty() {
                return None;
            }
            toks.push((s, true));
        } else if bytes[i] == b'.' {
            toks.push((".".to_string(), false));
            i += 1;
        } else if bytes[i].is_ascii_alphabetic() || bytes[i] == b'_' {
            let start = i;
            while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_' || bytes[i] == b'$') {
                i += 1;
            }
            toks.push((trimmed[start..i].to_string(), false));
        } else {
            return None;
        }
    }
    let is_kw = |idx: usize, kw: &str| toks.get(idx).is_some_and(|(w, q)| !q && w.eq_ignore_ascii_case(kw));
    if !(is_kw(0, "REFRESH") && is_kw(1, "MATERIALIZED") && is_kw(2, "VIEW")) {
        return None;
    }
    let mut idx = 3;
    if is_kw(idx, "CONCURRENTLY") {
        idx += 1;
    }
    let (mut name, mut quoted) = toks.get(idx)?.clone();
    if name == "." {
        return None;
    }
    idx += 1;
    if toks.get(idx).is_some_and(|(w, q)| !q && w == ".") {
        // Optional `public.<name>` schema qualification only.
        if !name.eq_ignore_ascii_case("public") {
            return None;
        }
        idx += 1;
        let next = toks.get(idx)?.clone();
        if next.0 == "." {
            return None;
        }
        name = next.0;
        quoted = next.1;
        idx += 1;
    }
    if is_kw(idx, "WITH") {
        idx += 1;
        if is_kw(idx, "NO") {
            idx += 1;
        }
        if !is_kw(idx, "DATA") {
            return None;
        }
        idx += 1;
    }
    if idx != toks.len() {
        return None;
    }
    Some(if quoted { name } else { name.to_ascii_lowercase() })
}

/// Rewrite uncast `?N` placeholders listed in `slots` (outside SQL strings, dollar-quoted
/// literals and comments, and not already followed by `::`) to `CAST(?N AS bigint)` so PostgreSQL
/// binds 64-bit Kumi `int` arguments as `bigint` instead of inferring `int4` from adjacent small
/// literals.
fn cast_narrow_ints(sql: &str, slots: &[usize]) -> String {
    let b = sql.as_bytes();
    let is_word = |c: u8| c.is_ascii_alphanumeric() || c == b'_' || c >= 0x80;
    let mut out = String::with_capacity(sql.len() + slots.len() * 16);
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'\'' || b[i] == b'"' {
            let start = i;
            let q = b[i];
            let escapes = q == b'\'' && i > 0 && matches!(b[i - 1], b'e' | b'E') && (i < 2 || !is_word(b[i - 2]));
            i += 1;
            while i < b.len() {
                if escapes && b[i] == b'\\' {
                    i = (i + 2).min(b.len());
                } else if b[i] == q {
                    if b.get(i + 1) == Some(&q) {
                        i += 2;
                        continue;
                    }
                    i += 1;
                    break;
                } else {
                    i += 1;
                }
            }
            out.push_str(&sql[start..i]);
            continue;
        }
        if b[i] == b'$' && (i == 0 || !is_word(b[i - 1])) && b.get(i + 1).is_some_and(|c| !c.is_ascii_digit()) {
            let mut j = i + 1;
            while j < b.len() && is_word(b[j]) {
                j += 1;
            }
            if j < b.len() && b[j] == b'$' {
                let tag = &sql[i..=j];
                let end = match sql[j + 1..].find(tag) {
                    Some(at) => j + 1 + at + tag.len(),
                    None => b.len(),
                };
                out.push_str(&sql[i..end]);
                i = end;
                continue;
            }
        }
        if b[i] == b'-' && b.get(i + 1) == Some(&b'-') {
            let start = i;
            while i < b.len() && b[i] != b'\n' {
                i += 1;
            }
            out.push_str(&sql[start..i]);
            continue;
        }
        if b[i] == b'/' && b.get(i + 1) == Some(&b'*') {
            let start = i;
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
            out.push_str(&sql[start..i]);
            continue;
        }
        if b[i] == b'?' && b.get(i + 1).is_some_and(u8::is_ascii_digit) {
            let start = i + 1;
            let mut end = start;
            while end < b.len() && b[end].is_ascii_digit() {
                end += 1;
            }
            let mut after = end;
            while after < b.len() && b[after].is_ascii_whitespace() {
                after += 1;
            }
            let explicit_cast = b.get(after) == Some(&b':') && b.get(after + 1) == Some(&b':');
            if !explicit_cast
                && let Ok(n) = sql[start..end].parse::<usize>()
                && slots.contains(&n)
            {
                out.push_str("CAST(?");
                out.push_str(&sql[start..end]);
                out.push_str(" AS bigint)");
                i = end;
                continue;
            }
            out.push_str(&sql[i..end]);
            i = end;
            continue;
        }
        let ch = sql[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

/// Drop the oldest schemas loaded for checking beyond the number that is kept.
fn prune(conn: &mut PgConn, keep: &str) {
    let old = conn.query("SELECT nspname::text FROM pg_namespace WHERE nspname LIKE 'kumi\\_check\\_%' ORDER BY oid DESC", &[]).unwrap_or_default();
    for row in old.iter().skip(KEEP_CHECK_SCHEMAS) {
        let name = text_at(row, 0);
        if name != keep {
            let _ = conn.batch(&format!("DROP SCHEMA IF EXISTS {} CASCADE", ident(&name)));
        }
    }
}

// ---------------------------------------------------------------------------------------
// Remembered results
// ---------------------------------------------------------------------------------------

/// What describing one query gave: what `describe` fills into the `Query`, and what it reported.
#[derive(Debug, Clone, Default)]
struct Outcome {
    positional: String,
    order: Vec<String>,
    cols: Vec<Col>,
    reads: BTreeSet<String>,
    writes: BTreeSet<String>,
    /// `(code, message, fix)`.
    diags: Vec<(String, String, Option<String>)>,
}

/// A diagnostic code read back from the cache, as the constant it was.
fn code(s: &str) -> &'static str {
    ["E101", "E102", "E103", "E104", "E106", "E107", "E109", "E120"].into_iter().find(|c| *c == s).unwrap_or("E101")
}

fn strs(list: impl IntoIterator<Item = String>) -> Json {
    Json::Arr(list.into_iter().map(Json::Str).collect())
}

fn strs_of(j: Option<&Json>) -> Vec<String> {
    match j {
        Some(Json::Arr(a)) => a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect(),
        _ => Vec::new(),
    }
}

impl Outcome {
    fn to_json(&self) -> Vec<(String, Json)> {
        let cols = self.cols.iter().map(|c| Json::Arr(vec![Json::Str(c.name.clone()), Json::Str(c.ty.name().to_string()), Json::Bool(c.nullable)])).collect();
        let diags = self
            .diags
            .iter()
            .map(|(c, m, f)| Json::Arr(vec![Json::Str(c.clone()), Json::Str(m.clone()), f.clone().map(Json::Str).unwrap_or(Json::Null)]))
            .collect();
        vec![
            ("p".into(), Json::Str(self.positional.clone())),
            ("o".into(), strs(self.order.iter().cloned())),
            ("c".into(), Json::Arr(cols)),
            ("r".into(), strs(self.reads.iter().cloned())),
            ("w".into(), strs(self.writes.iter().cloned())),
            ("d".into(), Json::Arr(diags)),
        ]
    }

    fn from_json(j: &Json) -> Option<Outcome> {
        let mut o = Outcome { positional: j.get("p")?.as_str()?.to_string(), order: strs_of(j.get("o")), ..Outcome::default() };
        o.reads = strs_of(j.get("r")).into_iter().collect();
        o.writes = strs_of(j.get("w")).into_iter().collect();
        if let Some(Json::Arr(cols)) = j.get("c") {
            for c in cols {
                let Json::Arr(parts) = c else { return None };
                let ty = match parts.get(1)?.as_str()? {
                    "int" => Ty::Int,
                    "float" => Ty::Float,
                    "text" => Ty::Text,
                    "bool" => Ty::Bool,
                    "date" => Ty::Date,
                    "datetime" => Ty::DateTime,
                    "uuid" => Ty::Uuid,
                    "json" => Ty::Json,
                    _ => return None,
                };
                o.cols.push(Col { name: parts.first()?.as_str()?.to_string(), ty, nullable: matches!(parts.get(2), Some(Json::Bool(true))) });
            }
        }
        if let Some(Json::Arr(diags)) = j.get("d") {
            for x in diags {
                let Json::Arr(parts) = x else { return None };
                o.diags.push((
                    parts.first()?.as_str()?.to_string(),
                    parts.get(1)?.as_str()?.to_string(),
                    parts.get(2).and_then(Json::as_str).map(str::to_string),
                ));
            }
        }
        Some(o)
    }
}

/// Everything about a query that decides how it is described.
fn query_key(q: &Query) -> String {
    let mut text = format!("{}\0{}\0{:?}\0{}\0{}\0", q.name, q.sql, q.returns, q.allow_scan, q.custom_plan);
    for (a, ty, opt) in &q.args {
        text.push_str(&format!("{a}:{}{}:{opt},", if q.lists.contains(a) { "list:" } else { "" }, ty.name()));
    }
    text.push('\0');
    for (c, (ty, opt)) in &q.cols_override {
        text.push_str(&format!("{c}:{}:{opt},", ty.name()));
    }
    format!("q{}", &sha(&text)[..32])
}

/// What every remembered result depends on besides its own query: the CLI and runtime that
/// produced it (`rules`), the server it was asked of and its version (`server`), the
/// runtime's own tables and the app's schema.
fn head_of(rules: &str, server: &str, schema_sql: &str) -> String {
    let system = kumi_rt::sysschema::system_schema(kumi_rt::db::Dialect::Postgres);
    sha(&format!("{rules}\0{server}\0{system}\0{schema_sql}"))
}

/// `.kumi/pg-check`: one JSON object per line. The first holds the checksum everything
/// below depends on and the app's tables; each of the others one remembered result.
struct Cache {
    path: PathBuf,
    head: String,
    tables: Option<BTreeMap<String, Vec<String>>>,
    old: HashMap<String, Json>,
    /// What this run used or added: the next file.
    kept: BTreeMap<String, Json>,
    changed: bool,
}

impl Cache {
    /// `server` is `server_stamp()`: results are remembered for one server at one version.
    fn load(root: &Path, schema_sql: &str, server: &str) -> Cache {
        let head = head_of(RULES, server, schema_sql);
        let mut c = Cache { path: root.join(".kumi").join("pg-check"), head, tables: None, old: HashMap::new(), kept: BTreeMap::new(), changed: false };
        let Ok(text) = std::fs::read_to_string(&c.path) else { return c };
        let mut lines = text.lines();
        let Some(first) = lines.next().and_then(|l| json::parse(l).ok()) else { return c };
        if first.get("head").and_then(Json::as_str) != Some(c.head.as_str()) {
            return c;
        }
        if let Some(Json::Obj(tables)) = first.get("tables") {
            c.tables = Some(tables.iter().map(|(t, cols)| (t.clone(), strs_of(Some(cols)))).collect());
        }
        for line in lines {
            if let Ok(j) = json::parse(line)
                && let Some(k) = j.get("k").and_then(Json::as_str)
            {
                c.old.insert(k.to_string(), j.clone());
            }
        }
        c
    }

    fn get(&mut self, key: &str) -> Option<Json> {
        let j = self.old.get(key)?.clone();
        self.kept.insert(key.to_string(), j.clone());
        Some(j)
    }

    fn put(&mut self, key: String, mut fields: Vec<(String, Json)>) {
        fields.insert(0, ("k".into(), Json::Str(key.clone())));
        self.kept.insert(key, Json::Obj(fields));
        self.changed = true;
    }

    fn save(&self) {
        let Some(tables) = &self.tables else { return };
        if !self.changed && self.kept.len() == self.old.len() {
            return;
        }
        let head = Json::Obj(vec![
            ("head".into(), Json::Str(self.head.clone())),
            ("tables".into(), Json::Obj(tables.iter().map(|(t, cols)| (t.clone(), strs(cols.iter().cloned()))).collect())),
        ]);
        let mut text = head.to_text();
        text.push('\n');
        for j in self.kept.values() {
            text.push_str(&j.to_text());
            text.push('\n');
        }
        let Some(folder) = self.path.parent() else { return };
        let tmp = folder.join(format!("pg-check.{}", std::process::id()));
        if std::fs::create_dir_all(folder).is_ok() && std::fs::write(&tmp, text).is_ok() && std::fs::rename(&tmp, &self.path).is_err() {
            let _ = std::fs::remove_file(&tmp);
        }
    }
}

// ---------------------------------------------------------------------------------------
// The check
// ---------------------------------------------------------------------------------------

struct Run<'a> {
    schema_sql: &'a str,
    cache: Cache,
    checker: Option<Checker>,
    /// The server could not be used; said once.
    dead: bool,
}

impl Run<'_> {
    fn checker(&mut self, d: &mut Diags) -> Option<&mut Checker> {
        if self.checker.is_none() && !self.dead {
            match Checker::open(self.schema_sql) {
                Ok(c) => self.checker = Some(c),
                Err((file, msg, fix)) => {
                    d.fix("E108", file, msg, fix);
                    self.dead = true;
                }
            }
        }
        self.checker.as_mut()
    }

    fn check_select(&mut self, sql: &str, d: &mut Diags) -> Result<(), String> {
        let key = format!("s{}", &sha(sql)[..32]);
        if let Some(j) = self.cache.get(&key) {
            return match j.get("e").and_then(Json::as_str) {
                Some(e) => Err(e.to_string()),
                None => Ok(()),
            };
        }
        let Some(c) = self.checker(d) else { return Ok(()) };
        let r = c.check_select(sql);
        self.cache.put(key, vec![("e".into(), r.clone().err().map(Json::Str).unwrap_or(Json::Null))]);
        r
    }

    /// The seed file loaded into the schema: its ids, or why it does not load. `None` when
    /// there is no server to ask (said elsewhere).
    fn seed(&mut self, sql: &str, d: &mut Diags) -> Option<Result<Vec<i64>, crate::seed::Failure>> {
        let key = format!("d{}", &sha(sql)[..32]);
        if let Some(j) = self.cache.get(&key) {
            return Some(match j.get("e").and_then(Json::as_str) {
                Some(msg) => Err(crate::seed::Failure {
                    at: j.get("n").and_then(Json::as_int).unwrap_or(1) as usize,
                    begins: j.get("b").and_then(Json::as_str).unwrap_or("").to_string(),
                    msg: msg.to_string(),
                }),
                None => Ok(match j.get("i") {
                    Some(Json::Arr(ids)) => ids.iter().filter_map(Json::as_int).collect(),
                    _ => Vec::new(),
                }),
            });
        }
        let r = self.checker(d)?.seed(sql);
        match &r {
            Ok(ids) => self.cache.put(key, vec![("i".into(), Json::Arr(ids.iter().map(|n| Json::Int(*n)).collect()))]),
            // A step around the seed failed, not a statement of it: nothing to remember or report.
            Err(f) if f.at == 0 => return None,
            Err(f) => self
                .cache
                .put(key, vec![("e".into(), Json::Str(f.msg.clone())), ("n".into(), Json::Int(f.at as i64)), ("b".into(), Json::Str(f.begins.clone()))]),
        }
        Some(r)
    }

    fn describe(&mut self, q: &mut Query, file: &str, d: &mut Diags) {
        let key = query_key(q);
        let cached = self.cache.get(&key).and_then(|j| Outcome::from_json(&j));
        let o = match cached {
            Some(o) => o,
            None => {
                let Some(c) = self.checker(d) else { return };
                let mut own = Diags::default();
                c.describe(q, file, &mut own);
                let o = Outcome {
                    positional: std::mem::take(&mut q.positional),
                    order: std::mem::take(&mut q.order),
                    cols: std::mem::take(&mut q.cols),
                    reads: std::mem::take(&mut q.reads),
                    writes: std::mem::take(&mut q.writes),
                    diags: own.list.into_iter().map(|x| (x.code.to_string(), x.msg, x.fix)).collect(),
                };
                // Never cache failed verdicts (e.g. E106 planner rejections on an empty check DB)
                // so fixing indexes or re-running check never gets stuck on a stale cached error.
                if o.diags.is_empty() {
                    self.cache.put(key, o.to_json());
                }
                o
            }
        };
        for (c, msg, fix) in o.diags {
            d.list.push(Diag { severity: crate::diag::Severity::Error, code: code(&c), file: file.to_string(), msg, fix });
        }
        q.positional = o.positional;
        q.order = o.order;
        q.cols = o.cols;
        q.reads = o.reads;
        q.writes = o.writes;
    }

    /// The same rules as `sql::Describer::check_spec`: what the queries do against what the
    /// spec declares.
    fn check_spec(&mut self, s: &mut Spec, tables: &BTreeMap<String, Vec<String>>, d: &mut Diags) {
        let file = s.file.clone();
        let (mut reads, mut writes) = (BTreeSet::new(), BTreeSet::new());
        let before = d.list.len();
        for q in &mut s.queries {
            self.describe(q, &file, d);
            crate::spec::check_page_write_sql(s.kind, q, &file, d);
            reads.extend(q.reads.iter().cloned());
            writes.extend(q.writes.iter().cloned());
        }
        let by = |t: &str, write: bool| {
            s.queries.iter().find(|q| if write { q.writes.contains(t) } else { q.reads.contains(t) }).map(|q| q.name.clone()).unwrap_or_default()
        };
        for t in &writes {
            if !s.writes.contains(t) {
                d.fix(
                    "E104",
                    &file,
                    format!("[query.{}] writes table `{t}`, which effects.write does not declare", by(t, true)),
                    format!("add \"{t}\" to effects.write"),
                );
            }
        }
        for t in &reads {
            // A table the script writes may also be read: one entry under write covers both.
            if !s.reads.contains(t) && !s.writes.contains(t) && !writes.contains(t) {
                d.fix(
                    "E104",
                    &file,
                    format!("[query.{}] reads table `{t}`, which effects.read does not declare", by(t, false)),
                    format!("add \"{t}\" to effects.read"),
                );
            }
        }
        // A query that does not prepare has unknown effects, so "declared but unused" would be a guess.
        if !d.list[before..].iter().any(|x| x.code == "E101" || x.code == "E108") && !self.dead {
            for t in &s.writes {
                if !writes.contains(t) {
                    d.fix("E105", &file, format!("effects.write declares `{t}`, but no query writes it"), format!("remove \"{t}\" from effects.write"));
                }
            }
            for t in &s.reads {
                if !reads.contains(t) && !writes.contains(t) {
                    d.fix("E105", &file, format!("effects.read declares `{t}`, but no query reads it"), format!("remove \"{t}\" from effects.read"));
                }
            }
        }
        for inv in &s.invariants {
            if let Err(e) = self.check_select(&inv.sql, d) {
                d.err("E110", &file, format!("invariant `{}`: {e}", inv.name));
            }
        }
        for ex in &s.examples {
            for (sql, _) in &ex.db {
                if let Err(e) = self.check_select(sql, d) {
                    d.err("E110", &file, format!("example `{}`: db check `{sql}`: {e}", ex.name));
                }
            }
            for (sql, _) in &ex.db_rows {
                if let Err(e) = self.check_select(&crate::codegen::rows_of(sql), d) {
                    d.err("E110", &file, format!("example `{}`: db check `{sql}` (counted as rows): {e}", ex.name));
                }
            }
        }
        if s.live && s.watch.is_empty() {
            s.watch = reads.iter().map(|t| crate::spec::Watch { table: t.clone(), key: None }).collect();
        }
        // What a query that does not prepare reads is not known, so "does not read" would be a guess.
        let unknown = d.list[before..].iter().any(|x| x.code == "E101" || x.code == "E108") || self.dead;
        for w in &s.watch {
            if !reads.contains(&w.table) {
                if unknown {
                    continue;
                }
                d.fix(
                    "E017",
                    &file,
                    format!("watch names table `{}`, which this page does not read", w.table),
                    format!("tables this page reads: {}", reads.iter().cloned().collect::<Vec<_>>().join(", ")),
                );
            } else if let Some((col, _)) = &w.key {
                let cols = tables.get(&w.table).cloned().unwrap_or_default();
                if !cols.contains(col) {
                    d.fix(
                        "E017",
                        &file,
                        format!("watch names column `{}.{col}`, which does not exist", w.table),
                        format!("columns of {}: {}", w.table, cols.join(", ")),
                    );
                }
            }
        }
        if !s.watch.is_empty() {
            s.live = true;
        }
    }
}

/// Describe every query of every script against a Postgres database loaded with the schema,
/// filling in the same fields `sql::check` fills in. Scripts of the shards in `skip` are left
/// alone: they have errors already, and whoever works on another shard need not wait for them.
pub fn check(app: &mut App, skip: &BTreeSet<String>, d: &mut Diags) {
    require_version(app.db_server_version);
    if let Some(need) = app.db_server_version {
        match server() {
            Ok(s) => {
                let got = parse_pg_major(&s.version).unwrap_or(0);
                if got < need {
                    d.fix(
                        "E108",
                        "kumi.toml",
                        format!("PostgreSQL server is version {} ({got}), and this app requires {need}+ (`[db] server_version = {need}`)", s.version),
                        format!("install PostgreSQL {need}+, set KUMI_PG_BIN to its bin folder, or point KUMI_PG at a PostgreSQL {need}+ server"),
                    );
                    return;
                }
            }
            Err(p) => {
                d.fix("E108", "kumi.toml", p.msg, p.fix);
                return;
            }
        }
    }
    let schema_sql = app.schema.clone();
    // Without a server to name, nothing remembered can be trusted and nothing is: the check
    // below then reports why there is none.
    let (server, known) = match server_stamp() {
        Ok(s) => (s, true),
        Err(_) => (random_hex(), false),
    };
    let mut run = Run { schema_sql: &schema_sql, cache: Cache::load(&app.root, &schema_sql, &server), checker: None, dead: false };
    // The tables come with the remembered results; without those, from the server.
    let tables = match run.cache.tables.clone() {
        Some(t) => t,
        None => {
            let Some(c) = run.checker(d) else { return };
            let t = c.tables();
            run.cache.tables = Some(t.clone());
            run.cache.changed = true;
            t
        }
    };
    for inv in &app.invariants {
        if let Err(e) = run.check_select(&inv.sql, d) {
            d.err("E110", "kumi.toml", format!("invariant `{}`: {e}", inv.name));
        }
    }
    for s in &mut app.specs {
        if !skip.contains(&s.id) && !skip.contains(&s.shard) {
            run.check_spec(s, &tables, d);
        }
    }
    // The seed file must load into this schema; the ids it gives are what property tests name.
    if let (Some(seed), Some(file)) = (app.seed.clone(), app.seed_file.clone()) {
        match run.seed(&seed, d) {
            Some(Ok(ids)) => app.seed_ids = ids,
            Some(Err(f)) => crate::seed::report(&file, &f, d),
            None => {}
        }
    }
    if !run.dead && known {
        run.cache.save();
    }
}

/// Tables with their columns, and the tables each statement asked about reads (`None` when the
/// server cannot say).
type Facts = (BTreeMap<String, Vec<String>>, Vec<Option<BTreeSet<String>>>);

/// For `kumi graph`, of an app that passed `check`: its tables, and what these SELECT
/// statements read.
pub(crate) fn facts(app: &App, selects: &[&str]) -> Facts {
    let server = server_stamp().unwrap_or_else(|_| random_hex());
    let mut run = Run { schema_sql: &app.schema, cache: Cache::load(&app.root, &app.schema, &server), checker: None, dead: false };
    // What this run does not ask for is still the check's: keep all of it.
    run.cache.kept = run.cache.old.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
    let mut d = Diags::default();
    let reads = selects
        .iter()
        .map(|sql| {
            let mut q = crate::graph::as_query(sql);
            let before = d.list.len();
            run.describe(&mut q, "kumi.toml", &mut d);
            (d.list.len() == before).then_some(q.reads)
        })
        .collect();
    if run.cache.changed && !run.dead {
        run.cache.save();
    }
    (run.cache.tables.clone().unwrap_or_default(), reads)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_permission_list_is_read_from_a_query_tree() {
        // A cut-down dump of `INSERT INTO notes (...) SELECT ... FROM users RETURNING id`.
        let dump = "({QUERY :commandType 3 :querySource 0 :canSetTag true :utilityStmt <> :resultRelation 1 :hasForUpdate false :rtable ({RANGETBLENTRY :rtekind 0 :relid 16399 :perminfoindex 1} {RANGETBLENTRY :rtekind 1 :subquery {QUERY :commandType 1 :utilityStmt <> :rtable ({RANGETBLENTRY :relid 16386}) :rteperminfos ({RTEPERMISSIONINFO :relid 16386 :inh true :requiredPerms 2 :checkAsUser 0 :selectedCols (b 8 9 10)}) :rowMarks <>}}) :rteperminfos ({RTEPERMISSIONINFO :relid 16399 :inh false :requiredPerms 3 :checkAsUser 0}) :rowMarks <>})";
        let t = read_tree(dump).unwrap();
        assert_eq!(t, Tree { utility: false, row_locks: false, perms: vec![(16386, 2), (16399, 3)], functions: BTreeSet::new() });
        // Functions the statement calls, wherever they sit.
        let t = read_tree("({QUERY :utilityStmt <> :targetList ({TARGETENTRY :expr {FUNCEXPR :funcid 2078 :funcresulttype 25 :args ({CONST} {FUNCEXPR :funcid 870 :args <>})}}) :rteperminfos <>})").unwrap();
        assert_eq!(t.functions, [870, 2078].into());
        let t = read_tree("({QUERY :commandType 6 :utilityStmt {DROPSTMT :objects ((\"notes\"))} :rteperminfos <>})").unwrap();
        assert!(t.utility && t.perms.is_empty());
        let t = read_tree("({QUERY :commandType 1 :utilityStmt <> :hasForUpdate true :rteperminfos ({RTEPERMISSIONINFO :relid 5 :inh true :requiredPerms 6}) :rowMarks ({ROWMARKCLAUSE :rti 1})})").unwrap();
        assert!(t.row_locks);
        assert!(read_tree("LOG: something else").is_none());
        // A name from the statement cannot pass for a node: PostgreSQL escapes its braces and spaces.
        let t = read_tree("({QUERY :utilityStmt <> :rtable ({RANGETBLENTRY :alias {ALIAS :aliasname \\{RTEPERMISSIONINFO\\ :relid\\ 1\\ :requiredPerms\\ 8}}) :rteperminfos <>})").unwrap();
        assert!(t.perms.is_empty());
    }

    #[test]
    fn an_index_condition_must_name_the_first_column() {
        assert!(mentions("(owner_id = $1)", "owner_id"));
        assert!(mentions("((owner_id = $2) AND (id = $1))", "id"));
        assert!(!mentions("(body = $1)", "n"));
        // Another table's column of the same name does not count, nor does a string.
        assert!(!mentions("(id = n.owner_id)", "owner_id"));
        assert!(!mentions("(note = 'owner_id'::text)", "owner_id"));
        assert!(mentions("(\"Owner Id\" = $1)", "Owner Id"));
        assert!(!mentions("(owner_id2 = $1)", "owner_id"));
    }

    #[test]
    fn scans_are_found_in_a_plan() {
        let indexes: HashMap<String, IndexInfo> = [
            ("notes_owner".to_string(), IndexInfo { table: "notes".into(), lead: Some("owner_id".into()), partial: false, pred: None, primary: false }),
            ("notes_two".to_string(), IndexInfo { table: "notes".into(), lead: Some("n".into()), partial: false, pred: None, primary: false }),
            ("notes_active".to_string(), IndexInfo { table: "notes".into(), lead: Some("id".into()), partial: true, pred: None, primary: false }),
            ("chunks_hnsw".to_string(), IndexInfo { table: "chunks".into(), lead: None, partial: false, pred: None, primary: false }),
            ("notes_pkey".to_string(), IndexInfo { table: "notes".into(), lead: Some("id".into()), partial: false, pred: None, primary: true }),
            ("users_pkey".to_string(), IndexInfo { table: "users".into(), lead: Some("id".into()), partial: false, pred: None, primary: true }),
            ("docs_fts_gin".to_string(), IndexInfo { table: "docs".into(), lead: None, partial: false, pred: None, primary: false }),
        ]
        .into();
        let found = |plan: &str| {
            let mut out = Vec::new();
            scans(&json::parse(plan).unwrap(), &indexes, false, true, &mut out);
            out
        };
        assert_eq!(
            found(r#"{"Node Type": "Seq Scan", "Relation Name": "notes", "Filter": "(body = $1)"}"#),
            vec![("notes".to_string(), "Seq Scan".to_string())]
        );
        assert!(found(r#"{"Node Type": "Index Scan", "Relation Name": "notes", "Index Name": "notes_owner", "Index Cond": "(owner_id = $1)"}"#).is_empty());
        // A partial index matched purely by its predicate has no Index Cond and is not a full scan.
        assert!(found(r#"{"Node Type": "Index Scan", "Relation Name": "notes", "Index Name": "notes_active"}"#).is_empty());
        // A pgvector HNSW / GiST KNN index scan ordered by distance under a Limit is bounded.
        assert!(
            found(
                r#"{"Node Type": "Limit", "Plans": [{"Node Type": "Index Scan", "Relation Name": "chunks", "Index Name": "chunks_hnsw", "Order By": "(embedding <=> $1)"}]}"#,
            )
            .is_empty()
        );
        // Without a Limit, an unbounded KNN scan is still flagged.
        assert_eq!(found(r#"{"Node Type": "Index Scan", "Relation Name": "chunks", "Index Name": "chunks_hnsw", "Order By": "(embedding <=> $1)"}"#).len(), 1);
        // A GIN FTS Bitmap Index Scan with Index Cond is bounded.
        assert!(
            found(
                r#"{"Node Type": "Bitmap Heap Scan", "Relation Name": "docs", "Plans": [{"Node Type": "Bitmap Index Scan", "Index Name": "docs_fts_gin", "Index Cond": "(tsv @@ plainto_tsquery('danish'::regconfig, $1))"}]}"#,
            )
            .is_empty()
        );
        // An index walked from end to end is a scan too, also below other nodes.
        let whole = found(
            r#"{"Node Type": "Limit", "Plans": [{"Node Type": "Bitmap Heap Scan", "Relation Name": "notes", "Plans": [{"Node Type": "Bitmap Index Scan", "Index Name": "notes_owner"}]}]}"#,
        );
        assert_eq!(whole.len(), 1);
        assert!(whole[0].0 == "notes" && whole[0].1.contains("whole of index notes_owner"), "{whole:?}");
        let skipped = found(r#"{"Node Type": "Index Only Scan", "Relation Name": "notes", "Index Name": "notes_two", "Index Cond": "(body = $1)"}"#);
        assert!(skipped[0].1.contains("first column `n`"), "{skipped:?}");
        // The newest rows end the walk after as many: what may leave some of them out does not.
        let ends = |child: &str| {
            let plan = json::parse(&format!(r#"{{"Node Type": "Limit", "Plans": [{child}]}}"#)).unwrap();
            let mut sub = Vec::new();
            ends_at_limit(&plan, &indexes, &mut sub)
        };
        let newest = r#"{"Node Type": "Index Scan", "Relation Name": "notes", "Index Name": "notes_pkey"}"#;
        let join = |how: &str, inner: &str| format!(r#"{{"Node Type": "Nested Loop", "Join Type": "{how}", "Plans": [{newest}, {inner}]}}"#);
        let owner = r#"{"Node Type": "Index Scan", "Relation Name": "users", "Index Name": "users_pkey", "Index Cond": "(id = notes.owner_id)"}"#;
        let sparse = r#"{"Node Type": "Index Scan", "Relation Name": "notes", "Index Name": "notes_two", "Index Cond": "(n = notes.id)"}"#;
        let kept = format!(r#"{{"Node Type": "Memoize", "Plans": [{owner}]}}"#);
        assert!(ends(newest) && ends(&join("Inner", owner)) && ends(&join("Inner", &kept)) && ends(&join("Left", sparse)));
        assert!(!ends(&join("Inner", sparse)) && !ends(&join("Semi", owner)));
        assert!(!ends(r#"{"Node Type": "Index Scan", "Index Name": "notes_pkey", "Filter": "(body = $1)"}"#));
        assert!(!ends(&format!(r#"{{"Node Type": "Sort", "Plans": [{newest}]}}"#)) && !ends_at_limit(&json::parse(newest).unwrap(), &indexes, &mut Vec::new()));
        // Bounded ORDER BY <indexed_col> DESC LIMIT :limit on any non-PK B-tree index (including
        // Incremental Sort for a secondary tie-breaker column, or inside a CTE/subquery).
        let btree_desc = r#"{"Node Type": "Index Scan", "Scan Direction": "Backward", "Relation Name": "notes", "Index Name": "notes_owner"}"#;
        assert!(ends(btree_desc));
        assert!(ends(&format!(r#"{{"Node Type": "Incremental Sort", "Plans": [{btree_desc}]}}"#)));
        assert!(!ends(&format!(r#"{{"Node Type": "Incremental Sort", "Filter": "(n > 0)", "Plans": [{btree_desc}]}}"#)));
        assert!(found(&format!(r#"{{"Node Type": "Subquery Scan", "Plans": [{{"Node Type": "Limit", "Plans": [{btree_desc}]}}]}}"#)).is_empty());
        // Correlated SubPlan in SELECT target list under a bounded Limit: the outer Index Scan
        // stays bounded, while the SubPlan itself is still checked for scans.
        let good_subplan = r#"{"Node Type": "Limit", "Plans": [{"Node Type": "Index Scan", "Parent Relationship": "Outer", "Scan Direction": "Backward", "Relation Name": "notes", "Index Name": "notes_pkey", "Plans": [{"Node Type": "Aggregate", "Parent Relationship": "SubPlan", "Plans": [{"Node Type": "Index Only Scan", "Relation Name": "notes", "Index Name": "notes_owner", "Index Cond": "(owner_id = notes.id)"}]}]}]}"#;
        assert!(found(good_subplan).is_empty());
        let bad_subplan = r#"{"Node Type": "Limit", "Plans": [{"Node Type": "Index Scan", "Parent Relationship": "Outer", "Scan Direction": "Backward", "Relation Name": "notes", "Index Name": "notes_pkey", "Plans": [{"Node Type": "Aggregate", "Parent Relationship": "SubPlan", "Plans": [{"Node Type": "Seq Scan", "Relation Name": "tags"}]}]}]}"#;
        assert_eq!(found(bad_subplan), vec![("tags".to_string(), "Seq Scan".to_string())]);
        // A SubPlan inside Filter still invalidates ends_at_limit because it can discard rows.
        let filtered_subplan = r#"{"Node Type": "Limit", "Plans": [{"Node Type": "Index Scan", "Parent Relationship": "Outer", "Scan Direction": "Backward", "Relation Name": "notes", "Index Name": "notes_pkey", "Filter": "(SubPlan 1)", "Plans": [{"Node Type": "Index Scan", "Parent Relationship": "SubPlan", "Relation Name": "users", "Index Name": "users_pkey", "Index Cond": "(id = notes.owner_id)"}]}]}"#;
        assert_eq!(found(filtered_subplan).len(), 1);
        // Left Join inner Bitmap Heap Scan -> bounded Bitmap Index Scan under Limit is bounded.
        let left_bmp = join(
            "Left",
            r#"{"Node Type": "Bitmap Heap Scan", "Relation Name": "docs", "Plans": [{"Node Type": "Bitmap Index Scan", "Index Name": "docs_fts_gin", "Index Cond": "(tsv @@ $1)"}]}"#,
        );
        assert!(ends(&left_bmp));
    }

    #[test]
    fn types_map_onto_kumis_three() {
        assert_eq!(
            (
                col_ty(20),
                col_ty(23),
                col_ty(25),
                col_ty(1043),
                col_ty(16),
                col_ty(TIMESTAMP),
                col_ty(1009),
                col_ty(UUID),
                col_ty(JSON),
                col_ty(JSONB),
                col_ty(FLOAT8)
            ),
            (
                Some(Ty::Int),
                Some(Ty::Int),
                Some(Ty::Text),
                Some(Ty::Text),
                Some(Ty::Bool),
                Some(Ty::DateTime),
                None,
                Some(Ty::Uuid),
                Some(Ty::Json),
                Some(Ty::Json),
                Some(Ty::Float)
            )
        );
        // A numeric the query computes arrives as an integer or as text depending on its value:
        // no declaration is true of it. A table's numeric column arrives as float (or text).
        assert_eq!((arrives_as(NUMERIC, true), arrives_as(NUMERIC, false), arrives_as(TIMESTAMP, true)), (None, Some(Ty::Float), Some(Ty::DateTime)));
        assert_eq!((arrives_as(20, true), arrives_as(16, false)), (Some(Ty::Int), Some(Ty::Bool)));
        assert!(param_ok(Ty::Int, 20) && !param_ok(Ty::Text, 20) && param_ok(Ty::Text, 25) && !param_ok(Ty::Int, 25));
        assert!(
            param_ok(Ty::Bool, 16)
                && !param_ok(Ty::Int, 16)
                && param_ok(Ty::DateTime, TIMESTAMP)
                && param_ok(Ty::Text, TIMESTAMP)
                && param_ok(Ty::Int, NUMERIC)
        );
        assert!(param_ok(Ty::Float, FLOAT8) && param_ok(Ty::Float, NUMERIC) && param_ok(Ty::Uuid, UUID) && param_ok(Ty::Json, JSONB));
    }

    #[test]
    fn remembered_results_belong_to_one_cli_one_server_and_one_schema() {
        let base = head_of("cli-1", "PostgreSQL 18.6, kumi's own server", "CREATE TABLE t (id BIGINT);");
        let others = [
            // Another build of the CLI: the SQL it sends, the types it maps, the rules it applies.
            head_of("cli-2", "PostgreSQL 18.6, kumi's own server", "CREATE TABLE t (id BIGINT);"),
            // Another version of the server, or another server.
            head_of("cli-1", "PostgreSQL 18.7, kumi's own server", "CREATE TABLE t (id BIGINT);"),
            head_of("cli-1", "PostgreSQL 18.6 at postgres://app@db:5432/shop", "CREATE TABLE t (id BIGINT);"),
            head_of("cli-1", "PostgreSQL 18.6, kumi's own server", "CREATE TABLE t (id BIGINT, n INT);"),
        ];
        for other in &others {
            assert_ne!(*other, base);
        }
        // The real one is made from the CLI's own fingerprint.
        assert_eq!(RULES, crate::driver::BUILD);
        // What names a server: its version and where it is, never its password.
        let named = stamp_of("18.6", Some("postgres://app:s3cret@db.internal:5432/shop"));
        assert_eq!(named, "PostgreSQL 18.6 at postgres://app@db.internal:5432/shop");
        let all = [
            named,
            stamp_of("18.7", Some("postgres://app:s3cret@db.internal:5432/shop")),
            stamp_of("18.6", Some("postgres://app@db.internal:5433/shop")),
            stamp_of("18.6", None),
            stamp_of("17.2", None),
        ];
        assert_eq!(all.iter().collect::<BTreeSet<_>>().len(), all.len());
        // A file remembered under another head is not read.
        let root = crate::tmpkit::own(std::env::temp_dir().join(format!("kumi-pgcache-{}", std::process::id())));
        let _ = std::fs::remove_dir_all(&root);
        let mut c = Cache::load(&root, "CREATE TABLE t (id BIGINT);", "server one");
        c.tables = Some(BTreeMap::new());
        c.put("q1".into(), vec![("p".into(), Json::Str("SELECT 1".into()))]);
        c.save();
        assert!(Cache::load(&root, "CREATE TABLE t (id BIGINT);", "server one").get("q1").is_some());
        assert!(Cache::load(&root, "CREATE TABLE t (id BIGINT);", "server two").get("q1").is_none());
        assert!(Cache::load(&root, "CREATE TABLE t (id TEXT);", "server one").get("q1").is_none());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_remembered_result_reads_back_the_same() {
        let o = Outcome {
            positional: "SELECT id, \"n\" FROM t WHERE a = ?1".into(),
            order: vec!["a".into()],
            cols: vec![Col { name: "id".into(), ty: Ty::Int, nullable: false }, Col { name: "n".into(), ty: Ty::Text, nullable: true }],
            reads: ["t".to_string()].into(),
            writes: BTreeSet::new(),
            diags: vec![("E106".into(), "reads every row of `t`\n(Seq Scan)".into(), Some("add an index".into())), ("E103".into(), "x".into(), None)],
        };
        let text = Json::Obj(o.to_json()).to_text();
        let back = Outcome::from_json(&json::parse(&text).unwrap()).unwrap();
        assert_eq!(Json::Obj(back.to_json()).to_text(), text);
        assert_eq!((back.cols.len(), back.cols[1].nullable, back.diags.len(), back.diags[1].2.clone()), (2, true, 2, None));
        assert_eq!(
            plain(&DbError("SQLSTATE 42703: column \"x\" does not exist (at character 8 of the statement)\n  hint: Perhaps you meant \"y\".".into())),
            "column \"x\" does not exist; hint: Perhaps you meant \"y\"."
        );
    }

    #[test]
    fn parses_initdb_version_across_homebrew_debian_and_prereleases() {
        assert_eq!(parse_pg_major("initdb (PostgreSQL) 17.12 (Homebrew)"), Some(17));
        assert_eq!(parse_pg_major("initdb (PostgreSQL) 18.1 (Ubuntu 18.1-1.pgdg24.04+1)"), Some(18));
        assert_eq!(parse_pg_major("initdb (PostgreSQL) 16.4"), Some(16));
        assert_eq!(parse_pg_major("initdb (PostgreSQL) 18beta1"), Some(18));
        assert_eq!(parse_pg_major("initdb (PostgreSQL) 17rc1 (Debian 17~rc1-1)"), Some(17));
        assert_eq!(parse_pg_major("initdb (PostgreSQL) (unexpected)"), None);
    }

    #[test]
    fn cast_narrow_ints_preserves_multibyte_utf8_in_literals_and_comments() {
        let sql = "SELECT 'Ingen anmærkninger' AS \"æøå\", ?1 /* kommentar æøå ?1 */ -- linje æøå ?1\nFROM t WHERE n = ?1 AND x = ?2::int4";
        let got = cast_narrow_ints(sql, &[1, 2]);
        assert_eq!(
            got,
            "SELECT 'Ingen anmærkninger' AS \"æøå\", CAST(?1 AS bigint) /* kommentar æøå ?1 */ -- linje æøå ?1\nFROM t WHERE n = CAST(?1 AS bigint) AND x = ?2::int4"
        );
    }

    #[test]
    fn parses_postmaster_pid_and_recognizes_crash_recovery_errors() {
        let sample = "12345\n/tmp/pg/data\n1734200000\n54391\n\n127.0.0.1\n";
        assert_eq!(parse_postmaster_pid(sample), Some((12345, 54391)));
        assert_eq!(parse_postmaster_pid("12345\nshort\n"), None);
        assert!(is_recovery_error("SQLSTATE 57P03: the database system is starting up"));
        assert!(is_recovery_error("FATAL: the database system is in recovery mode"));
        assert!(is_recovery_error("the database system is not yet accepting connections"));
        assert!(!is_recovery_error("connection refused"));
    }

    #[test]
    fn picks_unprivileged_pg_user_from_passwd() {
        let ubuntu = "root:x:0:0:root:/root:/bin/bash\ndaemon:x:1:1:daemon:/usr/sbin:/usr/sbin/nologin\nnobody:x:65534:65534:nobody:/nonexistent:/usr/sbin/nologin\npostgres:x:108:114:PostgreSQL administrator:/var/lib/postgresql:/bin/bash\n";
        assert_eq!(parse_passwd_for_pg(ubuntu), Some((108, 114, "postgres".into())));
        let minimal = "root:x:0:0:root:/root:/bin/sh\nnobody:x:65534:65534:nobody:/:/sbin/nologin\n";
        assert_eq!(parse_passwd_for_pg(minimal), Some((65534, 65534, "nobody".into())));
        let root_only = "root:x:0:0:root:/root:/bin/sh\n";
        assert_eq!(parse_passwd_for_pg(root_only), None);
    }

    #[test]
    fn partial_index_predicate_satisfies_leading_column_constraint() {
        let mut indexes = HashMap::new();
        indexes.insert(
            "idx_notes_pending_date".to_string(),
            IndexInfo {
                table: "notes".to_string(),
                lead: Some("pending".to_string()),
                partial: true,
                pred: Some("(pending = true)".to_string()),
                primary: false,
            },
        );
        let plan =
            kumi_rt::json::parse(r#"{"Node Type":"Index Scan","Index Name":"idx_notes_pending_date","Relation Name":"notes","Index Cond":"(due_date <= $1)"}"#)
                .unwrap();
        let mut out = Vec::new();
        scans(&plan, &indexes, false, true, &mut out);
        assert!(out.is_empty(), "expected no scan warning when partial predicate constrains lead column, got {out:?}");
    }

    #[test]
    fn mentions_handles_escaped_strings_and_has_sql_keyword_ignores_identifiers_and_literals() {
        assert!(!mentions(r"(body = E'it\'s owner_id')", "owner_id"));
        assert!(!mentions(r"(body = E'x')", "E"));
        assert!(mentions(r"(body = E'it\'s ok' AND owner_id = $1)", "owner_id"));

        assert!(!has_sql_keyword("SELECT id, utc_offset FROM notes ORDER BY id DESC LIMIT 10", "OFFSET"));
        assert!(!has_sql_keyword(
            "SELECT id, n.offset, \"offset\", 'OFFSET', $$OFFSET$$ /* OFFSET */ FROM notes -- OFFSET\nORDER BY id DESC LIMIT 10",
            "OFFSET"
        ));
        assert!(has_sql_keyword("SELECT id FROM notes ORDER BY id DESC LIMIT 10 OFFSET 5", "OFFSET"));
        assert!(has_sql_keyword("SELECT id FROM notes ORDER BY id DESC\noffset ?1", "OFFSET"));
    }

    #[test]
    fn cast_narrow_ints_preserves_dollar_quotes_escapes_and_nested_comments() {
        let sql = r"SELECT $$?1$$, $tag$?1$tag$, E'foo\'?1', /* a /* ?1 */ ?1 */ ?1, ?2 ::int4 FROM t";
        let got = cast_narrow_ints(sql, &[1, 2]);
        assert_eq!(got, r"SELECT $$?1$$, $tag$?1$tag$, E'foo\'?1', /* a /* ?1 */ ?1 */ CAST(?1 AS bigint), ?2 ::int4 FROM t");
    }

    #[test]
    fn conflicting_param_casts_detects_array_and_multiword_mismatches() {
        let check = |sql: &str| {
            let mut d = Diags::default();
            check_conflicting_param_casts(sql, "[query.q]", "spec.toml", &mut d);
            d.list
        };
        assert_eq!(check("SELECT :x::text[], :x::int").len(), 1);
        assert_eq!(check("SELECT :x::int[], :x::int").len(), 1);
        assert_eq!(check("SELECT :x::timestamptz, :x::text").len(), 1);
        assert!(check("SELECT :x::text, :x::timestamptz").is_empty());
        assert!(check("SELECT :x::timestamptz, :x::timestamp  with\n time zone").is_empty());
        assert!(check("SELECT :x::varchar(50), :x::text").is_empty());
        assert!(check("SELECT :x::varchar(50)[], :x::text[]").is_empty());
    }
}
