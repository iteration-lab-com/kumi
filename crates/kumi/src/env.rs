//! Named environments: `kumi serve --env <name>` and `kumi env list|new|copy|remove`.
//!
//! An environment is a development database of its own, a port of its own and, if there is
//! one, a settings file of its own. The code it runs is whatever the checkout holds: the
//! binary comes from the build cache, so an environment costs a database, not a build.
//!
//!   default             .kumi/dev.db               (PostgreSQL: schema dev_<app>_<checkout>)
//!   <name>              .kumi/env/<name>/dev.db    (PostgreSQL: that schema's name + _e_<name>)
//!
//! The default environment is what `kumi serve` has always run, untouched by any of this.
use crate::spec::Database;
use kumi_rt::db::{Conn, Val};
use kumi_rt::sha;
use std::path::{Path, PathBuf};

/// The name of the environment `kumi serve` runs without `--env`.
pub const DEFAULT: &str = "default";

/// One environment of one checkout.
pub struct Env {
    /// As the user wrote it. `default` for the default environment.
    pub name: String,
    /// The name as a folder and as part of a PostgreSQL schema name. `None`: the default.
    pub slug: Option<String>,
    /// Where its state is kept: `.kumi` for the default, `.kumi/env/<slug>` otherwise.
    pub dir: PathBuf,
}

/// A name as it can be a folder and part of a schema name: lower-case letters, digits and
/// underscores, at most 24 of them. A name that had to be changed to fit (a branch name with
/// a slash, upper case, a long one) gets six digits of its checksum, so two names never share
/// an environment by accident.
pub fn slug(name: &str) -> String {
    let mut s: String = name.chars().map(|c| if c.is_ascii_alphanumeric() { c.to_ascii_lowercase() } else { '_' }).collect();
    s.truncate(24);
    if s != name { format!("{s}_{}", &sha::hex(&sha::sha256(name.as_bytes()))[..6]) } else { s }
}

/// The port an environment listens on when `KUMI_ADDR` does not say: decided by its name
/// alone, so it is the same on every run and in every checkout. 8100 to 8999.
pub fn port(name: &str) -> u16 {
    let h = sha::sha256(name.as_bytes());
    8100 + u16::from_be_bytes([h[0], h[1]]) % 900
}

/// What the development database was built from, part by part: `kumi serve` makes the
/// database again when the schema or a migration changed, and keeps it, with the rows
/// someone made by hand, when only the seed file did (`changed_since`). The last line is
/// the one checksum an older kumi wrote, so that a database it made is known again.
pub fn stamp(schema: &str, seed: Option<&str>, root: &Path) -> String {
    // Migrations count too: the dev database is never migrated, it is built again from schema.sql.
    let migrations: String = crate::migrate::load(root).iter().map(|(name, sql)| format!("\n{name}\n{sql}")).collect();
    let of = |text: &str| sha::hex(&sha::sha256(text.as_bytes()));
    format!(
        "schema {}\nmigrations {}\nseed {}\nall {}\n",
        of(schema),
        of(&migrations),
        of(seed.unwrap_or("")),
        of(&format!("{schema}\n{}{migrations}", seed.unwrap_or("")))
    )
}

/// What changed since a development database was built.
#[derive(Debug, Default, PartialEq)]
pub struct Changed {
    /// What makes the database be built again: `schema.sql`, `a migration`.
    pub rebuilds: Vec<&'static str>,
    /// The seed file changed. The database is kept: its rows are worth more than the new seed's.
    pub seed: bool,
}

/// `built_from` is what `stamp` returned when the database was built (the file `dev.schema`),
/// `now` what it returns today.
pub fn changed_since(built_from: &str, now: &str) -> Changed {
    let part = |text: &str, key: &str| text.lines().find_map(|l| l.strip_prefix(key).and_then(|r| r.strip_prefix(' ')).map(str::to_string));
    let mut c = Changed::default();
    if part(built_from, "schema").is_none() {
        // Written by an kumi that kept one checksum of all three: which part changed is not known.
        if part(now, "all").as_deref() != Some(built_from.trim()) {
            c.rebuilds.push("schema.sql, a migration or the seed file");
        }
        return c;
    }
    if part(built_from, "schema") != part(now, "schema") {
        c.rebuilds.push("schema.sql");
    }
    if part(built_from, "migrations") != part(now, "migrations") {
        c.rebuilds.push("a migration");
    }
    c.seed = part(built_from, "seed") != part(now, "seed");
    c
}

fn check_name(name: &str) -> Result<(), String> {
    let ok =
        !name.is_empty() && name.len() <= 100 && name.chars().all(|c| c.is_ascii_alphanumeric() || "_-./".contains(c)) && !name.starts_with(['-', '.', '/']);
    if ok {
        return Ok(());
    }
    Err(format!(
        "`{name}` cannot name an environment\n  fix: use letters, digits, `_`, `-`, `.` and `/` (a branch name works), starting with a letter or digit"
    ))
}

/// The environment `name` of the app in `root`; `None` or `default` is the default one.
pub fn resolve(root: &Path, name: Option<&str>) -> Result<Env, String> {
    match name.filter(|n| *n != DEFAULT) {
        None => Ok(Env { name: DEFAULT.into(), slug: None, dir: root.join(".kumi") }),
        Some(n) => {
            check_name(n)?;
            let s = slug(n);
            Ok(Env { name: n.to_string(), dir: root.join(".kumi").join("env").join(&s), slug: Some(s) })
        }
    }
}

/// `KEY=value` lines of a settings file: blank lines and `#` comments skipped, `export ` and
/// one pair of quotes around the value allowed.
fn settings(text: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        let line = line.strip_prefix("export ").unwrap_or(line);
        let Some((k, v)) = line.split_once('=') else { continue };
        let (k, mut v) = (k.trim(), v.trim());
        if k.is_empty() || k.starts_with('#') || !k.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
            continue;
        }
        for q in ['"', '\''] {
            if v.len() >= 2 && v.starts_with(q) && v.ends_with(q) {
                v = &v[1..v.len() - 1];
                break;
            }
        }
        out.push((k.to_string(), v.to_string()));
    }
    out
}

impl Env {
    /// The settings file of this environment: `.env.<name>` in the app folder. The default
    /// environment has none, as before.
    pub fn settings_file(&self, root: &Path) -> Option<PathBuf> {
        self.slug.as_ref().map(|s| root.join(format!(".env.{s}")))
    }

    /// Where this environment's SQLite database is.
    pub fn sqlite(&self) -> PathBuf {
        self.dir.join("dev.db")
    }

    /// The address it listens on: `KUMI_ADDR` from the command's environment, then from the
    /// settings file, then the port its name gives. `None` for the default environment when
    /// nothing is set: the app's own default applies, as it always has.
    pub fn addr(&self, root: &Path) -> Option<String> {
        if let Ok(a) = std::env::var("KUMI_ADDR") {
            return Some(a);
        }
        self.own_addr(root)
    }

    /// The same without the command's `KUMI_ADDR`: where this environment listens when
    /// nobody says otherwise, which is what a list of several can show.
    fn own_addr(&self, root: &Path) -> Option<String> {
        let from_file =
            self.settings_file(root).and_then(|f| std::fs::read_to_string(f).ok()).and_then(|t| settings(&t).into_iter().rev().find(|(k, _)| k == "KUMI_ADDR"));
        match (from_file, &self.slug) {
            (Some((_, a)), _) => Some(a),
            (None, Some(_)) => Some(format!("127.0.0.1:{}", port(&self.name))),
            (None, None) => None,
        }
    }

    /// The file a server of this environment keeps locked while it lives (`KUMI_SERVING`).
    fn serving_file(&self) -> PathBuf {
        self.dir.join("serving")
    }

    /// Whether it is being served. The server of a named environment holds a lock on a file
    /// in the environment's folder for as long as it lives, so this is right whatever address
    /// it listens on (`KUMI_ADDR=... kumi serve --env <name>`), and is not fooled by
    /// another program, or the same name in another checkout, answering at the address the
    /// name gives. The default environment has no folder of its own: for it, something that
    /// answers at its address counts.
    pub fn running(&self, root: &Path) -> bool {
        if self.slug.is_some() {
            // Free: nobody serves it, and the lock is let go again when `file` is dropped.
            return std::fs::File::open(self.serving_file()).is_ok_and(|file| matches!(file.try_lock(), Err(std::fs::TryLockError::WouldBlock)));
        }
        let addr = self.own_addr(root).unwrap_or_else(|| "127.0.0.1:8080".into());
        use std::net::ToSocketAddrs;
        addr.to_socket_addrs()
            .ok()
            .and_then(|mut a| a.next())
            .is_some_and(|a| std::net::TcpStream::connect_timeout(&a, std::time::Duration::from_millis(150)).is_ok())
    }

    /// For `kumi serve`: make the environment's folder, hand the app its address and its
    /// settings, and say where it runs. For the default environment this does nothing at all.
    /// `fresh`: its database was just created or rebuilt.
    /// `reloading`: true during `kumi serve --watch` rebuilds while the previous child still holds the port.
    pub fn prepare(&self, root: &Path, cmd: &mut std::process::Command, database: &str, fresh: bool, reloading: bool) -> Result<(), String> {
        let Some(slug) = &self.slug else { return Ok(()) };
        std::fs::create_dir_all(&self.dir).map_err(|e| format!("{}: {e}", self.dir.display()))?;
        let _ = std::fs::write(self.dir.join("name"), &self.name);
        let file = root.join(format!(".env.{slug}"));
        let mut from_file = 0;
        if let Ok(text) = std::fs::read_to_string(&file) {
            for (k, v) in settings(&text) {
                // What `serve` decides itself is not a setting, and the command line wins over the file.
                if ["KUMI_DEV", "KUMI_DB", "KUMI_SEED", "KUMI_SERVING"].contains(&k.as_str()) {
                    eprintln!("kumi serve: {} sets {k}, which `kumi serve` decides itself; ignored", file.display());
                } else if std::env::var_os(&k).is_none() {
                    cmd.env(&k, &v);
                    from_file += 1;
                }
            }
        }
        let addr = self.addr(root).unwrap_or_default();
        cmd.env("KUMI_ADDR", &addr);
        // The app locks this file while it serves: see `running`. By its full path, since the
        // app runs in the app folder and this command may have been given a relative one.
        let folder = std::fs::canonicalize(&self.dir).map_err(|e| format!("{}: {e}", self.dir.display()))?;
        cmd.env("KUMI_SERVING", folder.join("serving"));
        if !reloading && std::net::TcpListener::bind(&addr).is_err() {
            return Err(format!(
                "{addr} is in use, so environment `{}` cannot listen there. It may be running already, or another environment's name gives the same port\n  fix: stop what listens there, or choose an address: KUMI_ADDR=127.0.0.1:<port> kumi serve --env {}",
                self.name, self.name
            ));
        }
        println!(
            "kumi serve: environment `{}` · http://{addr} · database {database} ({}){}",
            self.name,
            if fresh { "new, from the seed" } else { "kept from the last run" },
            if from_file > 0 { format!(" · {from_file} setting{} from .env.{slug}", if from_file == 1 { "" } else { "s" }) } else { String::new() }
        );
        Ok(())
    }
}

// ---------------------------------------------------------------------------------------
// kumi env
// ---------------------------------------------------------------------------------------

/// What `kumi env` needs to know about the app, read from `kumi.toml` alone so that it
/// works while a script has an error.
struct AppFiles {
    name: String,
    database: Database,
    stamp: Option<String>,
    schema: String,
}

fn app_files(root: &Path) -> Result<AppFiles, String> {
    let t = std::fs::read_to_string(root.join("kumi.toml"))
        .map_err(|e| format!("kumi.toml: {e}"))?
        .parse::<toml::Table>()
        .map_err(|e| format!("kumi.toml: {e}"))?;
    let get = |k: &str| t.get(k).and_then(|v| v.as_str()).map(str::to_string);
    let name = get("name").ok_or("kumi.toml has no `name`")?;
    let database = if get("database").as_deref() == Some("postgres") { Database::Postgres } else { Database::Sqlite };
    let schema = std::fs::read_to_string(root.join(get("schema").unwrap_or_else(|| "schema.sql".into()))).ok();
    let seed = get("seed").and_then(|f| std::fs::read_to_string(root.join(f)).ok());
    Ok(AppFiles { name, database, stamp: schema.as_ref().map(|s| stamp(s, seed.as_deref(), root)), schema: schema.unwrap_or_default() })
}

/// Every named environment this checkout has a folder for.
fn named(root: &Path) -> Vec<Env> {
    let mut out: Vec<Env> = std::fs::read_dir(root.join(".kumi").join("env"))
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.path().is_dir())
        .filter_map(|e| {
            let slug = e.file_name().into_string().ok()?;
            let name =
                std::fs::read_to_string(e.path().join("name")).ok().map(|n| n.trim().to_string()).filter(|n| !n.is_empty()).unwrap_or_else(|| slug.clone());
            Some(Env { name, slug: Some(slug), dir: e.path() })
        })
        .collect();
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out
}

fn pg_problem(p: crate::pg::Problem) -> String {
    format!("{}\n  fix: {}", p.msg, p.fix)
}

fn pg_err(e: kumi_rt::db::DbError) -> String {
    e.0
}

fn texts(c: &mut dyn Conn, sql: &str) -> Result<Vec<String>, String> {
    Ok(c.query(sql, &[])
        .map_err(pg_err)?
        .iter()
        .filter_map(|r| match r.first() {
            Some(Val::Text(s)) => Some(s.clone()),
            _ => None,
        })
        .collect())
}

/// Whether the environment has a database, and what it was built from.
fn state(app: &AppFiles, root: &Path, e: &Env) -> Result<&'static str, String> {
    let has = match app.database {
        Database::Sqlite => e.sqlite().exists(),
        Database::Postgres => {
            let schema = crate::pg::env_schema(&app.name, root, e.slug.as_deref());
            let mut c = crate::pg::connect().map_err(pg_problem)?;
            !texts(&mut c, &format!("SELECT c.relname::text FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace WHERE n.nspname = '{schema}' AND c.relkind = 'r' LIMIT 1"))?.is_empty()
        }
    };
    let built_from = std::fs::read_to_string(e.dir.join("dev.schema")).ok();
    let changed = match (&built_from, &app.stamp) {
        (Some(built), Some(now)) => Some(changed_since(built, now)),
        _ => None,
    };
    Ok(match (has, changed) {
        (false, _) => "no database yet: the next `serve` creates it from the seed",
        (true, Some(c)) if c.rebuilds.is_empty() && !c.seed => "database as schema.sql is now",
        (true, Some(c)) if c.rebuilds.is_empty() => "database as schema.sql is now, from an older seed (kept; `serve --fresh` makes it again)",
        (true, _) => "database from an older schema.sql or migration: the next `serve` rebuilds it from the seed",
    })
}

fn where_db(app: &AppFiles, root: &Path, e: &Env) -> String {
    match app.database {
        Database::Sqlite => e.sqlite().strip_prefix(root).unwrap_or(&e.sqlite()).display().to_string(),
        Database::Postgres => format!("schema {}", crate::pg::env_schema(&app.name, root, e.slug.as_deref())),
    }
}

fn list(root: &Path, app: &AppFiles, json: bool) -> Result<(), String> {
    let mut envs = vec![resolve(root, None)?];
    envs.extend(named(root));
    let width = envs.iter().map(|e| e.name.len()).max().unwrap_or(7);
    for e in &envs {
        let addr = e.own_addr(root).unwrap_or_else(|| "127.0.0.1:8080".into());
        let (st, running, db) = (state(app, root, e)?, e.running(root), where_db(app, root, e));
        if json {
            let mut s = String::from("{\"name\":");
            kumi_rt::json::str_into(&mut s, &e.name);
            s.push_str(",\"url\":");
            kumi_rt::json::str_into(&mut s, &format!("http://{addr}"));
            s.push_str(",\"database\":");
            kumi_rt::json::str_into(&mut s, &db);
            s.push_str(&format!(",\"running\":{running},\"state\":"));
            kumi_rt::json::str_into(&mut s, st);
            s.push('}');
            println!("{s}");
        } else {
            println!("{:<width$}  http://{addr:<15}  {}  {db}  ({st})", e.name, if running { "running" } else { "stopped" });
        }
    }
    Ok(())
}

/// A consistent copy of `from`'s data as it is now into `to`, which is replaced. The source
/// may be serving: on SQLite the copy is one read transaction (`VACUUM INTO`), on PostgreSQL
/// one transaction that sees a single moment.
/// Copy a folder and everything in it. A folder that is not there is nothing to copy.
fn copy_folder(from: &Path, to: &Path) -> std::io::Result<()> {
    let Ok(entries) = std::fs::read_dir(from) else { return Ok(()) };
    std::fs::create_dir_all(to)?;
    for e in entries.flatten() {
        let (src, dst) = (e.path(), to.join(e.file_name()));
        if src.is_dir() {
            copy_folder(&src, &dst)?;
        } else {
            std::fs::copy(&src, &dst)?;
        }
    }
    Ok(())
}

fn copy(root: &Path, app: &AppFiles, from: &Env, to: &Env) -> Result<String, String> {
    if to.slug.is_none() {
        return Err("the default environment is not copied over\n  fix: copy into a named one: kumi env copy default <name>".into());
    }
    if to.running(root) {
        return Err(format!("environment `{}` is being served: its database cannot be replaced under it\n  fix: stop it first", to.name));
    }
    std::fs::create_dir_all(&to.dir).map_err(|e| format!("{}: {e}", to.dir.display()))?;
    std::fs::write(to.dir.join("name"), &to.name).map_err(|e| e.to_string())?;
    let what = match app.database {
        Database::Sqlite => {
            let (src, dst) = (from.sqlite(), to.sqlite());
            if !src.exists() {
                return Err(format!(
                    "environment `{}` has no database yet ({})\n  fix: run it once: kumi serve{}",
                    from.name,
                    src.display(),
                    from.slug.as_ref().map(|_| format!(" --env {}", from.name)).unwrap_or_default()
                ));
            }
            // Written beside its place and moved there: a failed copy leaves the old database.
            let part = to.dir.join("dev.db.copying");
            let _ = std::fs::remove_file(&part);
            let c = rusqlite::Connection::open_with_flags(&src, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_URI)
                .map_err(|e| format!("{}: {e}", src.display()))?;
            c.busy_timeout(std::time::Duration::from_secs(10)).map_err(|e| e.to_string())?;
            c.execute("VACUUM INTO ?1", [part.to_string_lossy().as_ref()]).map_err(|e| format!("copying {}: {e}", src.display()))?;
            for ext in ["db-wal", "db-shm"] {
                let _ = std::fs::remove_file(to.dir.join(format!("dev.{ext}")));
            }
            std::fs::rename(&part, &dst).map_err(|e| format!("{}: {e}", dst.display()))?;
            format!("{} ({} bytes)", dst.strip_prefix(root).unwrap_or(&dst).display(), std::fs::metadata(&dst).map(|m| m.len()).unwrap_or(0))
        }
        Database::Postgres => {
            let (src, dst) = (crate::pg::env_schema(&app.name, root, from.slug.as_deref()), crate::pg::env_schema(&app.name, root, to.slug.as_deref()));
            // The copy runs the app's schema.sql: it is made signed in as the role the copy
            // will belong to, which may read the source for as long as the copy takes.
            let mut c = crate::pg::env_plain(&dst, Some(&src)).and_then(|p| p.connect()).map_err(pg_problem)?;
            let copied = pg_copy(&mut c, &src, &dst, &app.schema);
            if copied.is_err() {
                let _ = c.rollback();
            }
            crate::pg::done_reading(&dst, &src);
            let rows = copied.map_err(|e| {
                format!("copying schema {src} to {dst}: {e}\n  fix: if `{}` was built from another schema.sql than the one here, serve it once (it is rebuilt from the seed) and copy again", from.name)
            })?;
            format!("schema {dst} ({rows} rows)")
        }
    };
    // Kept files go with the rows that name them.
    let _ = std::fs::remove_dir_all(to.dir.join("files"));
    copy_folder(&from.dir.join("files"), &to.dir.join("files")).map_err(|e| format!("copying the kept files of `{}`: {e}", from.name))?;
    // The copy was built from what the source was built from.
    match std::fs::read(from.dir.join("dev.schema")) {
        Ok(s) => std::fs::write(to.dir.join("dev.schema"), s).map_err(|e| e.to_string())?,
        Err(_) => {
            let _ = std::fs::remove_file(to.dir.join("dev.schema"));
        }
    }
    Ok(what)
}

/// PostgreSQL: build `dst` as a new database gets built (the runtime's own tables as the
/// source has them, then `schema.sql`), and fill every table from `src`, all inside one
/// transaction, so the rows are those of one moment and a failure leaves nothing behind.
fn pg_copy(c: &mut dyn Conn, src: &str, dst: &str, schema_sql: &str) -> Result<u64, String> {
    c.begin(true).map_err(pg_err)?;
    let tables = texts(
        c,
        &format!(
            "SELECT c.relname::text FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace WHERE n.nspname = '{src}' AND c.relkind = 'r' ORDER BY 1"
        ),
    )?;
    if tables.is_empty() {
        return Err(format!("schema {src} holds no tables: that environment has no database yet"));
    }
    c.batch(&format!(
        "DROP SCHEMA IF EXISTS \"{dst}\" CASCADE; {}; SET LOCAL search_path TO \"{dst}\"; SET LOCAL client_min_messages = warning",
        kumi_rt::postgres::create_schema(dst)
    ))
    .map_err(pg_err)?;
    for t in tables.iter().filter(|t| t.starts_with("kumi_")) {
        c.batch(&format!("CREATE TABLE \"{dst}\".\"{t}\" (LIKE \"{src}\".\"{t}\" INCLUDING ALL)")).map_err(pg_err)?;
    }
    c.batch(schema_sql).map_err(|e| format!("schema.sql: {}", e.0))?;
    // Rows go in as they are: no trigger of the app fires for them, and no foreign key is
    // checked row by row (the source satisfied them). A role that may not switch that off
    // gets the tables in the order their foreign keys allow, with triggers firing.
    let quiet = c.batch("SAVEPOINT kumi_copy; SET LOCAL session_replication_role = replica; RELEASE SAVEPOINT kumi_copy").is_ok();
    let mut order = tables.clone();
    if !quiet {
        c.batch("ROLLBACK TO SAVEPOINT kumi_copy").map_err(pg_err)?;
        let edges = c
            .query(&format!("SELECT conrelid::regclass::text, confrelid::regclass::text FROM pg_constraint WHERE contype = 'f' AND connamespace = '{dst}'::regnamespace AND conrelid <> confrelid"), &[])
            .map_err(pg_err)?;
        let name = |v: Option<&Val>| match v {
            Some(Val::Text(s)) => s.rsplit('.').next().unwrap_or(s).trim_matches('"').to_string(),
            _ => String::new(),
        };
        let edges: Vec<(String, String)> = edges.iter().map(|r| (name(r.first()), name(r.get(1)))).collect();
        let mut placed: Vec<String> = Vec::new();
        while placed.len() < order.len() {
            let ready: Vec<String> =
                order.iter().filter(|t| !placed.contains(t) && edges.iter().all(|(child, parent)| child != *t || placed.contains(parent))).cloned().collect();
            if ready.is_empty() {
                return Err("the tables refer to each other in a circle, and this database user may not load rows with foreign keys unchecked (session_replication_role)".into());
            }
            placed.extend(ready);
        }
        order = placed;
    }
    let mut rows = 0;
    for t in &order {
        let cols = |schema: &str| {
            format!(
                "SELECT column_name::text FROM information_schema.columns WHERE table_schema = '{schema}' AND table_name = '{t}' AND is_generated = 'NEVER' ORDER BY ordinal_position"
            )
        };
        let (have, want) = (texts(c, &cols(src))?, texts(c, &cols(dst))?);
        if want.is_empty() {
            return Err(format!("table `{t}` is in the source and not in schema.sql"));
        }
        let list: Vec<String> = have.iter().filter(|col| want.contains(col)).map(|col| format!("\"{col}\"")).collect();
        let list = list.join(", ");
        rows += c
            .exec(&format!("INSERT INTO \"{dst}\".\"{t}\" ({list}) OVERRIDING SYSTEM VALUE SELECT {list} FROM \"{src}\".\"{t}\""), &[])
            .map_err(|e| format!("table `{t}`: {}", e.0))?;
    }
    kumi_rt::postgres::sync_sequences(c).map_err(pg_err)?;
    c.commit().map_err(pg_err)?;
    Ok(rows)
}

fn remove(root: &Path, app: &AppFiles, e: &Env) -> Result<(), String> {
    if e.slug.is_none() {
        return Err("the default environment is not removed\n  fix: `kumi serve --fresh` builds its database again from the seed".into());
    }
    if !e.dir.exists() {
        return Err(format!("there is no environment `{}` here\n  fix: `kumi env list` shows the ones there are", e.name));
    }
    if e.running(root) {
        return Err(format!("environment `{}` is being served\n  fix: stop it first", e.name));
    }
    if app.database == Database::Postgres {
        let schema = crate::pg::env_schema(&app.name, root, e.slug.as_deref());
        crate::pg::connect().map_err(pg_problem)?.batch(&format!("DROP SCHEMA IF EXISTS \"{schema}\" CASCADE")).map_err(pg_err)?;
        crate::pg::drop_env_role(&schema);
    }
    std::fs::remove_dir_all(&e.dir).map_err(|err| format!("{}: {err}", e.dir.display()))
}

const USAGE: &str = "usage: kumi env list
       kumi env new <name>
       kumi env copy <from> <to>     a snapshot of <from>'s data as it is now; `default` names the default one
       kumi env remove <name>
       kumi serve --env <name>       run the app in that environment (created on first use)";

/// `kumi env ...`
/// A snapshot of the environment `from` as it is now, as an environment of its own under
/// `name`, for `kumi replay`: the source may be serving, and is only read.
pub fn snapshot(root: &Path, from: Option<&str>, name: &str) -> Result<Env, String> {
    let app = app_files(root)?;
    let (from, to) = (resolve(root, from)?, resolve(root, Some(name))?);
    std::fs::create_dir_all(&to.dir).and_then(|()| std::fs::write(to.dir.join("name"), name)).map_err(|e| format!("{}: {e}", to.dir.display()))?;
    match copy(root, &app, &from, &to) {
        Ok(_) => Ok(to),
        Err(e) => {
            let _ = remove(root, &app, &to);
            Err(e)
        }
    }
}

/// Remove a snapshot `snapshot` made, with its database.
pub fn drop_snapshot(root: &Path, e: &Env) -> Result<(), String> {
    remove(root, &app_files(root)?, e)
}

pub fn command(root: &Path, args: &[String], json: bool) -> i32 {
    let done = (|| -> Result<i32, String> {
        let app = app_files(root)?;
        let arg = |i: usize| args.get(i).map(String::as_str);
        match (arg(0), arg(1), arg(2)) {
            (None | Some("list"), None, None) => list(root, &app, json)?,
            (Some("new"), Some(name), None) => {
                let e = resolve(root, Some(name))?;
                if e.slug.is_none() || e.dir.exists() {
                    return Err(format!(
                        "environment `{name}` is already there\n  fix: `kumi serve --env {name}` runs it; `kumi env remove {name}` deletes it"
                    ));
                }
                std::fs::create_dir_all(&e.dir).and_then(|()| std::fs::write(e.dir.join("name"), name)).map_err(|err| format!("{}: {err}", e.dir.display()))?;
                println!("created environment `{name}`: http://{} · {}", e.own_addr(root).unwrap_or_default(), where_db(&app, root, &e));
                println!("  kumi serve --env {name}            runs it; its database is created from the seed on first start");
                println!("  kumi env copy default {name}       gives it the default environment's data instead");
                println!(
                    "  .env.{}  settings for it, one KEY=value per line (optional; keep it out of git if it holds secrets)",
                    e.slug.as_deref().unwrap_or("")
                );
            }
            (Some("copy"), Some(from), Some(to)) => {
                let (f, t) = (resolve(root, Some(from))?, resolve(root, Some(to))?);
                let started = std::time::Instant::now();
                let what = copy(root, &app, &f, &t)?;
                println!(
                    "copied environment `{from}` to `{to}`: {what} · {} ms{}",
                    started.elapsed().as_millis(),
                    if f.running(root) { " · the source kept serving" } else { "" }
                );
                println!("  kumi serve --env {to}");
            }
            (Some("remove"), Some(name), None) => {
                remove(root, &app, &resolve(root, Some(name))?)?;
                println!("removed environment `{name}`");
            }
            _ => {
                eprintln!("{USAGE}");
                return Ok(2);
            }
        }
        Ok(0)
    })();
    done.unwrap_or_else(|e| {
        eprintln!("kumi env: {e}");
        1
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_becomes_a_folder_a_schema_and_a_port() {
        // A plain name is its own slug; anything else is made to fit and told apart by a checksum.
        assert_eq!(slug("preview"), "preview");
        assert_eq!(slug("pr_12"), "pr_12");
        let branch = slug("feature/Login-Page");
        assert!(branch.starts_with("feature_login_page_") && branch.len() == "feature_login_page_".len() + 6, "{branch}");
        assert_ne!(slug("a/b"), slug("a_b"));
        assert_ne!(slug("a/b"), slug("a-b"));
        let long = slug(&"x".repeat(60));
        assert!(long.len() == 31 && long.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_'), "{long}");
        // The port depends on the name alone and stays in its range.
        assert_eq!(port("preview"), port("preview"));
        for n in ["a", "preview", "feature/login", "staging", "pr-1", "pr-2"] {
            assert!((8100..9000).contains(&port(n)), "{n}: {}", port(n));
        }
        assert_ne!(port("pr-1"), port("pr-2"));
        // Names that cannot be one.
        for bad in ["", "-x", ".x", "/x", "a b", "a;b", "ä"] {
            assert!(check_name(bad).is_err(), "{bad:?}");
        }
        let root = Path::new("/app");
        assert!(resolve(root, None).unwrap().slug.is_none() && resolve(root, Some("default")).unwrap().dir == root.join(".kumi"));
        assert_eq!(resolve(root, Some("preview")).unwrap().dir, root.join(".kumi/env/preview"));
    }

    #[test]
    fn a_settings_file_is_key_value_lines() {
        let got = settings("# mail\nKUMI_MAIL=log\nexport KUMI_SECRET=\"a secret with spaces\"\n\nNAME = 'x=y'\nnot a setting\n=nothing\nBAD KEY=1\n");
        assert_eq!(got, [("KUMI_MAIL".to_string(), "log".to_string()), ("KUMI_SECRET".into(), "a secret with spaces".into()), ("NAME".into(), "x=y".into())]);
    }
}
