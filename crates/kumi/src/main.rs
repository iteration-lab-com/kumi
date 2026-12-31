//! `kumi`: check, test, build and run an Kumi app.
#![cfg_attr(not(test), forbid(unsafe_code))]
// For unit tests only: what they put in the temp folder is gone when the test binary ends.
mod affected;
mod client;
mod cloud;
mod codegen;
mod component;
mod css;
mod desktop;
mod diag;
mod doctor;
mod driver;
mod env;
mod graph;
mod icon;
mod interp;
mod islands;
mod land;
mod mcp;
mod migrate;
mod mobile;
mod overview;
mod pg;
mod plan;
mod prebuilt;
mod quick;
mod release;
mod seed;
mod self_update;
mod spec;
mod sql;
#[cfg(test)]
#[path = "../tests/tmpkit/mod.rs"]
mod tmpkit;
mod tmpl;
mod upgrade;
mod verify;

use diag::Diags;
use driver::{Mode, Opts};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::time::Instant;

const HELP: &str = "kumi: one request, one script, one contract.

usage: kumi <command> [options]

  check [--no-compile]
                    spec checks, SQL checks and a compile check of every shard (--no-compile
                    stops after spec, SQL, migration, CSS and island checks without invoking rustc)
  test [filter...]  check, then run every script's examples and property test, compiled:
                    the verdict. While they build, kumi's interpreter runs the same tests
                    and its result is printed first, as preliminary.
                    kumi test <shard>/<script> runs just that script (e.g. kumi test notes/add)
                    filter: a shard, <shard>/<script>, or part of a test name; several
                    filters (`kumi test a b/c`) run the tests any of them picks
  test --quick [filter...]
                    the loop while writing, with no test build: kumi's interpreter runs the
                    examples and property tests (how the script behaves), and the compiler
                    checks the code (whether it is valid, as `check`). Not a test result:
                    the interpreter does not judge validity, and no compiled test ran. A
                    script the interpreter does not run gets its shard's compiled tests.
  test --affected [base], check --affected [base]
                    only the scripts that what changed can reach, and why each: the files git
                    says changed since the last commit (with a base, since this branch left it:
                    `--affected main`), followed through helpers, partials, layouts, types,
                    tables and fixtures. What cannot be followed selects every script. With
                    --quick too
  verify [--runs N] [--steps M] [--seed S] [--json]
                    check app invariants after mixed calls on SQLite or PostgreSQL (32 runs × 12 steps,
                    seed 1). Shrink a failure to a replayable sequence.
  engines [filter]  make every call of every test in both engines and compare all each call
                    did (result, mails, jobs, session, page, tables): for reporting a difference
  build             compile the app to .kumi/dev/<name> (--release: .kumi/release/<name>, and
                    next to it <name>.manifest.toml: the hash of every script, the schema and
                    each migration, and what built them)
  release diff <old manifest> <new manifest>
                    which scripts a deploy changes, adds and removes, and whether the database changes
  release rollback <manifest> --script <shard>/<name> --to <older manifest>
                    build that release with the one script as it was in the older one (sources
                    from git, by the commits the manifests record); refused when the older
                    script no longer passes the checks and its tests against this release
  serve             build and run locally on a development database (.kumi/dev.db; for a
                    postgres app a schema in the server kumi runs), which keeps its rows
                    from one start to the next and is made again from the seed when
                    schema.sql or a migration changed, or with --fresh
                    serve --env <name>: the same in a named environment, with a database and
                    a port of its own (.kumi/env/<name>/; the port follows from the name unless
                    KUMI_ADDR is set) and its settings from .env.<name> if that file exists
                    serve --fixtures a,b: also seed named fixtures from [fixtures] in kumi.toml
                    serve --stop [--env <name>]: stop the running dev server for that environment
  jobs [--env <name>] [--db <path|url>] [--json]
                    inspect queued, claimed, failed, and completed jobs in the database
                    jobs queue <shard>/<name> ['<json>'] [--env <name>] [--db <path|url>] [--json]:
                    enqueue one job into the environment's database (or --db / KUMI_DB)
  env [list]        this checkout's environments: address, database, whether one is running
  env new <name>    create an environment (also done by the first `serve --env <name>`)
  env copy <from> <to>
                    give <to> a snapshot of <from>'s data as it is now; <from> may be serving.
                    `default` names the environment `kumi serve` runs without --env
  env remove <name> delete an environment and its database
  env pull [--env production|staging|preview] [--out <file>]
                    pull decrypted environment variables from your `[cloud]` target into a 0600 `.env` file
  deploy [--env production|staging] [--artifact <ref>] [--summary <msg>] [--skip-drift] [--dry-run]
                    verify secret drift against `[cloud]` and trigger a deployment
  preview [--pr <num>] [--branch <name>] [--ttl <hours>] [--password <pw>]
                    provision an isolated preview environment and print its URL
  logs [--level debug|info|warn|error|fatal] [--q <query>] [--follow]
                    stream recent application logs from your `[cloud]` target
  init <name> [--site | --with <component>,<component>]
                    create an empty app in a new folder. --site creates a marketing-site
                    starter (layout, CSS, landing page, form action with form_anchor, thanks
                    page). --with starts it with ready-made modules instead (`kumi components`
                    lists them): a layout, a home page and each component added and tested,
                    so the app runs at once: kumi init shop --with accounts,teams
  new <shard>/<name> [--kind action|page|job]
                    create a script from a template
  show <shard>/<name>|<shard>|all [--full]
                    print what a script's body can use (Input, Output, Error, Cx, queries), a
                    shard's scripts with their contracts, or `show all` for an overview of the
                    whole app in less than 10 KB: kumi.toml, the tables, every script, and
                    files in full as far as they fit (--full prints everything, however long)
  impact <target> [--json]
                    what a change to one thing reaches, before it is made: the scripts that
                    read and write it, live pages, invariants, files, and the `kumi test` that
                    verifies the change. <target>: table:<name>, column:<table>.<column>,
                    script:<shard>/<name>, job:, role:, helper:, partial:, layout:, type:<name>,
                    scripts/<shard>/queries.toml, or a bare name when only one thing has it
  graph [--json]    the app as a graph: tables, scripts, jobs, live pages, invariants, helpers,
                    partials, layouts, types, roles and hosts, and what uses what, as the
                    checks proved it. --json: every node and edge
  replay <call id> [--env <name>] [--db <copy>] [--quick] [--json]
                    run a recorded call again (KUMI_RECORD) with its input, caller, seed and
                    time, on a snapshot of the environment's database, or on --db: a copy of a
                    SQLite file (a snapshot of it is used) or the URL of a PostgreSQL database
                    that is a copy. The call runs in a transaction that is rolled back; the
                    answer, the statements, the rows changed and whether it ended as recorded
                    are printed. --quick runs it in kumi's interpreter instead of the
                    compiled script: nothing is built, and the outcome is compared, not the
                    answer's bytes
  routes            list every route and job
  secrets           list every secret environment variable the app declares, whether it is
                    required or optional, and whether it is set in the current environment
  render <shard>/<page> [--actor <id>:<role>] [--input '<json>']
                    render one page against a seeded in-memory database and print the HTML
                    (or JSON for format = \"json\" pages) to stdout without starting a server
  migrate new <name>
                    write the next migrations/NNNN_<name>.sql, pre-filled with the SQL that
                    takes the migrations so far to schema.sql
  migrate status    list the migrations and say whether together they give schema.sql
  migrate baseline <file>
                    write the first migration from the schema.sql an existing database was
                    created from, so the server can tell what that database already has
  client ts|swift|kotlin [--out <dir>]
                    write a typed client for the app's scripts: one function per script, its
                    input, output and errors as types, the session, live pages as
                    subscriptions (default folder: clients/<language>)
  mobile ios|android [--out <dir>]
                    write a native app project around the app's pages: tabs, a navigation
                    stack, pull to refresh, native bridge, offline banner, deep links and
                    the typed client (default folder: mobile/<platform>)
  desktop macos|linux|windows|build|dev [--release] [--out <dir>]
                    write, build or launch a native desktop app around the app's pages
                    (WKWebView on macOS, WebKitGTK on Linux, WebView2 on Windows) with an
                    embedded local server or remote URL (default folder: desktop/<platform>)
  land [branch] [--check]
                    bring the current git branch onto <branch> (default: the repository's main
                    branch) by contract: a conflict is the same script or the same table changed
                    on both sides, the merged app is checked and tested (only shards whose inputs
                    changed do any work), and only then is the branch moved. Nothing is pushed.
                    --check moves nothing; --json prints the decision as data
  components        list the ready-made modules this kumi carries (api keys, an audit log, ...)
  add <component> [--from <folder>] [--layout <name>] [--set <name>=<value>] [--as <name>] [--dry-run]
                    copy a component into the app as code the app owns: scripts, schema
                    statements, a migration. Says first what it adds and what it can reach
                    (hosts, secrets, tables), refuses to overwrite anything, checks and tests
                    the app with the component in a copy, and writes only when that passes.
                    --dry-run writes nothing; --from takes a component from a folder or
                    from a git repository (https://..., ssh://..., git@host:path or
                    file://..., then #<branch, tag or commit> if not the default branch):
                    one commit is fetched, the lock records it, and the screen says script
                    by script what the code reaches and what to read first
  component status [name]
                    what the app changed in each component since it was copied, and whether
                    a newer version is there
  component update <name> [--from <folder>] [--keep <path>] [--dry-run]
                    bring a newer version of a component in: a three-way merge between what
                    was copied, the newer version and the app's files, checked and tested in
                    a copy first. A file both changed is refused, with both versions written
                    out; --keep <path> says the app's version already holds upstream's change
  component remove <name> [--dry-run]
                    remove a previously added component's scripts, partials, static files,
                    reference copy (`components/<name>/`) and lock entry; shared files
                    (`schema.sql`, `seed.sql`, `kumi.toml`, `migrations/`) are left untouched
  upgrade [--check] [--dry-run]
                    rewrite kumi.toml, specs and script bodies from the format they are written
                    in to the one this kumi reads, and print what changed. --check writes nothing
                    and exits 1 when there is something to upgrade; --dry-run writes nothing and
                    exits 0
  self-update [--check] [--dry-run] [--to <version>] [--from <path|url>]
                    update or switch this kumi binary to the pinned project version (`kumi` in
                    kumi.toml or .kumi-version), `--to <version>`, or the latest release,
                    verifying SHA-256 and swapping the binary atomically
  docs [topic]      how to write scripts, as small as the question: with nothing, the list of
                    topics; `kumi docs query` one topic; `kumi docs E106` one diagnostic;
                    `kumi docs short` the short guide; `kumi docs guide` the complete one,
                    `kumi docs guide <heading>` one section of it (`kumi docs contents`
                    lists the headings)
  mcp               serve these commands to an agent as tools, over the Model Context Protocol
                    on standard input and output (docs, routes, show, impact, graph, check, test,
                    new, replay, migrate_status, components, add, component_status)
  password <text>   print the hash of <text> for a seed file or an example, as
                    cx.password.hash would store it, at the low cost tests use;
                    --release: at the cost a built server uses, with a salt of its own
  seal <text>       print <text> encrypted as `enc:v1:...` for a seed file or example, using
                    the deterministic dev/test key; --key-env <NAME> reads the key from that
                    env var, and --release uses a random nonce with KUMI_ENCRYPTION_KEY
  pg [status|url|stop]
                    for a postgres app: the PostgreSQL server kumi runs for
                    checks, tests and `serve` (KUMI_PG=<url> makes it use yours instead)
  clean [--force] [--art] [--older-than <dur>]
                    delete this app's .kumi folder and the machine's cached artifacts, and
                    stop and delete the PostgreSQL server kumi runs (--force kills a stuck
                    PostgreSQL with SIGKILL; --art cleans only compiled artifacts, optionally
                    filtered by --older-than 1h|30m|7d)
  doctor [--json]   check this machine's toolchain (rustc >= 1.98, cargo, cc, prebuilt cache,
                    fast linker, islands bundler, PostgreSQL, desktop/mobile SDKs)
  version [--check] [--json]
                    print this kumi's version and the format of app files it reads (--check
                    checks the project's version pin and latest stable release; --json prints
                    structured version details)

options:
  --dir <path>      the app folder (default: the nearest folder with kumi.toml)
  --json            print diagnostics as JSON lines
  --release         optimized build
  --fresh           ignore cached artifacts and cached test results
  --quick           with `test`: interpreter and compiler check instead of compiled tests
  --affected        with `test` and `check`: only the scripts that what changed can reach
  --no-compile      with `check`: run spec, SQL, migration and asset checks without invoking rustc
  --out <dir>       where `client`, `mobile` and `desktop` write
  --check           with `land`: decide and verify, move nothing
  --env <name>      with `serve`: the environment to run in
  --port <port>     with `serve`: TCP port on 127.0.0.1 to listen on (overrides KUMI_ADDR)
  --addr <h:p>      with `serve`: address to listen on, e.g. 0.0.0.0:3000 (overrides KUMI_ADDR)
  --watch           with `serve`: rebuild and restart automatically when app files change
  --stop            with `serve`: stop the dev server running for this environment
  --fixtures <list> with `serve`: comma-separated fixture names from [fixtures] to load into the dev DB
  --dry-run         with `add` and `component update`: say what would change, write nothing
  --from <folder>   with `add` and `component`: take the component from this folder, or
                    from the git repository at this address (`<address>#<ref>` for a
                    branch, a tag or a commit)
  --keep <path>     with `component update`: keep the app's version of this file
  --set <name>=<value>
                    with `add`: a parameter of the component (a table to make it for)
  --as <name>       with `add`: the name the copy has in this app, to add one component twice
  --layout <name>   with `add`: the app's layout the component's pages use
  --with <list>     with `init`: the components the new app starts with, separated by commas
  --site            with `init`: create a marketing-site starter (layout, CSS, landing page, form)
  --key-env <name>  with `seal`: read the encryption key from this environment variable
  --actor <id:role> with `render`: signed-in actor for the rendered page (e.g. 1:admin)
  --input <json>    with `render`: JSON object of page input fields (default: {})
  --force           with `clean`: force-stop (SIGKILL) a stuck local PostgreSQL server before deleting
  --art             with `clean`: prune only cached compiled artifacts (~/.cache/kumi/art)
  --older-than <d>  with `clean --art`: only remove artifacts older than this duration (e.g. 1h, 30m, 7d)
";

/// What `kumi help <command>` and `kumi <command> --help` print: that command's entries and
/// its options. The whole help is 17 KB, and an agent that asks about one command pays for all
/// of it in every request that follows. No command, or one there is not: the whole.
fn help_for(cmd: &str) -> String {
    // An entry is a line indented by two and the deeper lines under it.
    let entries = |part: &str| -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for l in part.lines() {
            match (l.starts_with("  ") && !l.starts_with("   "), out.last_mut()) {
                (true, _) => out.push(format!("{l}\n")),
                (false, Some(last)) if !l.is_empty() => {
                    last.push_str(l);
                    last.push('\n');
                }
                _ => {}
            }
        }
        out
    };
    let (commands, options) = HELP.split_once("\noptions:\n").unwrap_or((HELP, ""));
    let of_cmd = |e: &String| e.lines().next().is_some_and(|l| l.split(", ").any(|way| way.split_whitespace().next() == Some(cmd)));
    let own: String = entries(commands).into_iter().filter(of_cmd).collect();
    if cmd.is_empty() || own.is_empty() {
        return HELP.to_string();
    }
    let named = format!("`{cmd}");
    let flags: String = entries(options)
        .into_iter()
        .filter(|e| match e.split_once(" with `") {
            Some(_) => e.split(&named).skip(1).any(|after| after.starts_with(['`', ' '])),
            None => e.starts_with("  --dir") || e.starts_with("  --json"),
        })
        .collect();
    format!("usage: kumi <command> [options]\n\n{own}\noptions:\n{flags}\n`kumi help` lists every command, `kumi docs` how to write scripts.\n")
}

#[derive(Clone)]
struct Args {
    cmd: String,
    rest: Vec<String>,
    dir: Option<PathBuf>,
    json: bool,
    release: bool,
    fresh: bool,
    quick: bool,
    /// `test --affected [base]`, `check --affected [base]`: the base is the word in `rest`.
    affected: bool,
    verify: verify::Options,
    no_compile: bool,
    kind: String,
    out: Option<PathBuf>,
    /// `land --check`: decide and verify, move nothing.
    check: bool,
    /// `serve --env <name>`.
    env: Option<String>,
    /// `serve --port <port>`.
    port: Option<u16>,
    /// `serve --addr <host:port>`.
    addr: Option<String>,
    /// `serve --watch`: rebuild and restart automatically on file change.
    watch: bool,
    /// `serve --stop`: stop the running dev server for this environment.
    stop: bool,
    /// `serve --fixtures a,b`: named fixtures from `[fixtures]` to load into the dev DB.
    fixtures: Option<String>,
    /// `release rollback --script <shard>/<name> --to <manifest>`.
    script: Option<String>,
    to: Option<String>,
    /// `add --dry-run`, `--from <folder>`, `--layout <name>`.
    dry_run: bool,
    from: Option<PathBuf>,
    layout: Option<String>,
    /// `component update --keep <path>`, as often as it is given.
    keep: Vec<String>,
    /// `replay <id> --db <copy>`: the database to replay on.
    db: Option<String>,
    /// `add --set <name>=<value>` (as often as given) and `add --as <name>`.
    set: Vec<String>,
    as_name: Option<String>,
    /// `init --with <component>,<component>`: the components a new app starts with.
    with: Option<String>,
    /// `init --site`: create a marketing-site starter app.
    site: bool,
    /// `seal --key-env <NAME>`: env var holding the encryption key to seal with.
    key_env: Option<String>,
    /// `render --actor <id>:<role>`.
    actor: Option<String>,
    /// `render --input <json>`.
    input: Option<String>,
    /// `deploy --artifact <ref>`, `--summary <msg>`, `--skip-drift`.
    artifact: Option<String>,
    summary: Option<String>,
    skip_drift: bool,
    /// `preview --pr <n>`, `--branch <name>`, `--ttl <hours>`, `--password <pw>`.
    pr: Option<i64>,
    branch: Option<String>,
    ttl: Option<i64>,
    password: Option<String>,
    /// `logs --level <lvl>`, `--q <query>`, `--follow`.
    level: Option<String>,
    q: Option<String>,
    follow: bool,
    /// `clean --force`, `--art`, `--older-than <dur>`.
    force: bool,
    art: bool,
    older_than: Option<String>,
    /// `show all --full`: print every file of the app, however long that gets.
    full: bool,
}

/// The command line, or the exit code when it asks for help or cannot be read. A flag kumi
/// does not know is refused: a mistyped one must not be taken for a test filter or ignored.
fn parse_args(args: impl Iterator<Item = String>) -> Result<Args, i32> {
    let mut a = Args {
        cmd: String::new(),
        rest: Vec::new(),
        dir: None,
        json: false,
        release: false,
        fresh: false,
        quick: false,
        affected: false,
        verify: verify::Options::default(),
        no_compile: false,
        kind: "action".into(),
        out: None,
        check: false,
        env: None,
        port: None,
        addr: None,
        watch: false,
        stop: false,
        fixtures: None,
        script: None,
        to: None,
        dry_run: false,
        from: None,
        layout: None,
        keep: Vec::new(),
        db: None,
        set: Vec::new(),
        as_name: None,
        with: None,
        site: false,
        key_env: None,
        actor: None,
        input: None,
        artifact: None,
        summary: None,
        skip_drift: false,
        pr: None,
        branch: None,
        ttl: None,
        password: None,
        level: None,
        q: None,
        follow: false,
        force: false,
        art: false,
        older_than: None,
        full: false,
    };
    let mut it = args;
    let value = |flag: &str, v: Option<String>| {
        v.filter(|v| !v.starts_with("--")).ok_or_else(|| {
            eprintln!("kumi: {flag} needs a value\n  fix: see `kumi help`");
            2
        })
    };
    while let Some(x) = it.next() {
        match x.as_str() {
            "--help" | "-h" => {
                print!("{}", help_for(&a.cmd));
                return Err(0);
            }
            "--dir" => a.dir = Some(PathBuf::from(value("--dir", it.next())?)),
            "--json" => a.json = true,
            "--release" => a.release = true,
            "--fresh" => a.fresh = true,
            "--quick" => a.quick = true,
            "--affected" => a.affected = true,
            flag @ ("--runs" | "--steps" | "--seed") if a.cmd == "verify" => a.verify.set(flag, &value(flag, it.next())?)?,
            "--no-compile" => a.no_compile = true,
            "--check" => a.check = true,
            "--version" | "-V" => {
                println!("{}", version());
                return Err(0);
            }
            "--kind" => a.kind = value("--kind", it.next())?,
            "--out" => a.out = Some(PathBuf::from(value("--out", it.next())?)),
            "--env" => a.env = Some(value("--env", it.next())?),
            "--port" => {
                let raw = value("--port", it.next())?;
                match raw.parse::<u16>().ok().filter(|p| *p > 0) {
                    Some(p) => a.port = Some(p),
                    None => {
                        eprintln!("kumi: --port `{raw}` must be a port number from 1 to 65535");
                        return Err(2);
                    }
                }
            }
            "--addr" => a.addr = Some(value("--addr", it.next())?),
            "--watch" => a.watch = true,
            "--stop" => a.stop = true,
            "--fixtures" => a.fixtures = Some(value("--fixtures", it.next())?),
            "--script" => a.script = Some(value("--script", it.next())?),
            "--to" => a.to = Some(value("--to", it.next())?),
            "--dry-run" => a.dry_run = true,
            "--from" => a.from = Some(PathBuf::from(value("--from", it.next())?)),
            "--layout" => a.layout = Some(value("--layout", it.next())?),
            "--keep" => a.keep.push(value("--keep", it.next())?),
            "--db" => a.db = Some(value("--db", it.next())?),
            "--set" => a.set.push(value("--set", it.next())?),
            "--as" => a.as_name = Some(value("--as", it.next())?),
            "--with" => a.with = Some(value("--with", it.next())?),
            "--site" => a.site = true,
            "--key-env" => a.key_env = Some(value("--key-env", it.next())?),
            "--actor" => a.actor = Some(value("--actor", it.next())?),
            "--input" => a.input = Some(value("--input", it.next())?),
            "--artifact" => a.artifact = Some(value("--artifact", it.next())?),
            "--summary" => a.summary = Some(value("--summary", it.next())?),
            "--skip-drift" => a.skip_drift = true,
            "--pr" => {
                let raw = value("--pr", it.next())?;
                match raw.parse::<i64>().ok().filter(|n| *n > 0) {
                    Some(n) => a.pr = Some(n),
                    None => {
                        eprintln!("kumi: --pr `{raw}` must be a positive integer");
                        return Err(2);
                    }
                }
            }
            "--branch" => a.branch = Some(value("--branch", it.next())?),
            "--ttl" => {
                let raw = value("--ttl", it.next())?;
                match raw.parse::<i64>().ok().filter(|n| *n > 0) {
                    Some(n) => a.ttl = Some(n),
                    None => {
                        eprintln!("kumi: --ttl `{raw}` must be a positive number of hours");
                        return Err(2);
                    }
                }
            }
            "--password" => a.password = Some(value("--password", it.next())?),
            "--level" => a.level = Some(value("--level", it.next())?),
            "--q" => a.q = Some(value("--q", it.next())?),
            "--follow" | "-f" => a.follow = true,
            "--force" => a.force = true,
            "--art" => a.art = true,
            "--older-than" => a.older_than = Some(value("--older-than", it.next())?),
            "--full" => a.full = true,
            flag if flag.starts_with('-') && flag.len() > 1 => {
                eprintln!(
                    "kumi: unknown option `{flag}`\n  fix: the options are --dir <path>, --json, --release, --fresh and, for single commands, --quick (test), --affected (test, check), --no-compile (check), --kind (new), --out (client, mobile), --check (land, upgrade), --env, --port, --addr, --watch, --stop and --fixtures (serve), --script and --to (release rollback), --dry-run, --from, --layout, --set and --as (add), --keep (component update), --with and --site (init), --key-env (seal), --actor and --input (render); see `kumi help`"
                );
                return Err(2);
            }
            _ if a.cmd.is_empty() => a.cmd = x,
            _ => a.rest.push(x),
        }
    }
    Ok(a)
}

/// What `kumi version` prints: the release, and the format of app files it reads.
fn version() -> String {
    format!("kumi {} (format {})", env!("CARGO_PKG_VERSION"), upgrade::FORMAT)
}

fn find_root(dir: Option<PathBuf>) -> Result<PathBuf, String> {
    let start = match dir {
        Some(d) => d,
        None => std::env::current_dir().map_err(|e| e.to_string())?,
    };
    let start = start.canonicalize().map_err(|e| format!("{}: {e}", start.display()))?;
    let mut cur: &Path = &start;
    let legacy_manifest = concat!("err", "and.toml");
    loop {
        if cur.join("kumi.toml").exists() {
            return Ok(cur.to_path_buf());
        }
        if cur.join(legacy_manifest).exists() {
            return Err(format!(
                "found legacy `{legacy_manifest}` in {} instead of `kumi.toml`\n  fix: rename `{legacy_manifest}` to `kumi.toml` (and update any `{} =` pin to `kumi =`)",
                cur.display(),
                concat!("err", "and")
            ));
        }
        match cur.parent() {
            Some(p) => cur = p,
            None => {
                return Err(format!(
                    "no kumi.toml in {} or any folder above it\n  fix: run this in an app's folder (or name it: --dir <path>); `kumi init <name>` makes a new app",
                    start.display()
                ));
            }
        }
    }
}

fn ms(t: Instant) -> String {
    let e = t.elapsed();
    if e.as_millis() < 10 { format!("{:.1} ms", e.as_secs_f64() * 1000.0) } else { format!("{} ms", e.as_millis()) }
}

/// The shard a diagnostic belongs to, when it is about one script: its file lies in
/// `scripts/<shard>/<script>/`. Everything else (kumi.toml, schema.sql, the seed file,
/// migrations, layouts, static files) is about the whole app.
fn shard_of(file: &str) -> Option<&str> {
    let (shard, rest) = file.strip_prefix("scripts/")?.split_once('/')?;
    (!rest.is_empty()).then_some(shard)
}

/// How many error problems are about the whole app, and how many about each shard.
/// Warnings are printed but never block a shard or fail a command.
fn sort_problems(d: &Diags) -> (usize, BTreeMap<String, usize>) {
    let (mut app_wide, mut by_shard) = (0, BTreeMap::new());
    for x in &d.list {
        if x.severity != diag::Severity::Error {
            continue;
        }
        match shard_of(&x.file) {
            Some(shard) => *by_shard.entry(shard.to_string()).or_insert(0) += 1,
            None => app_wide += 1,
        }
    }
    (app_wide, by_shard)
}

/// An app that passed the checks that concern all of it.
struct Loaded {
    app: spec::App,
    timing: String,
    /// Problems found in single scripts (and any non-blocking warnings).
    diags: Diags,
    /// The shards those error problems are in, with how many each.
    bad: BTreeMap<String, usize>,
}

impl Loaded {
    /// Print the problems and fail, for a command that needs every shard.
    fn whole_app(self, json: bool) -> Result<(spec::App, String), i32> {
        if self.bad.is_empty() {
            if !self.diags.list.is_empty() {
                self.diags.print(json);
            }
            return Ok((self.app, self.timing));
        }
        self.diags.print(json);
        let n = self.diags.error_count();
        eprintln!("kumi: {n} problem{} found", if n == 1 { "" } else { "s" });
        Err(1)
    }
}

/// L0 and L1. A problem with the app as a whole stops here, printed. Problems in single
/// scripts come back with the app: the shards they are in are skipped, the others go on.
fn load(root: &Path, json: bool) -> Result<Loaded, i32> {
    let mut d = Diags::default();
    let t0 = Instant::now();
    let app = spec::load(root, &mut d);
    component::name_updates(root, &mut d);
    if app.is_some() {
        upgrade::check_deprecations(root, &mut d);
    }
    let l0 = ms(t0);
    let Some(mut app) = app else {
        d.print(json);
        return Err(1);
    };
    let t1 = Instant::now();
    let (app_wide, _bad) = sort_problems(&d);
    if app_wide == 0 {
        let mut skip_scripts: BTreeSet<String> = BTreeSet::new();
        for x in &d.list {
            // Only skip SQL checking for a script whose spec/query contract itself failed to parse;
            // missing examples (`E012`) or body issues (`E009`/`E010`) do not prevent SQL checks.
            if x.severity != diag::Severity::Error || matches!(x.code, "E009" | "E010" | "E011" | "E012" | "E013" | "E020" | "E021") {
                continue;
            }
            let f = x.file.strip_prefix("./").unwrap_or(&x.file);
            if let Some(rest) = f.strip_prefix("scripts/") {
                let mut parts = rest.split('/');
                if let (Some(sh), Some(nm)) = (parts.next(), parts.next()) {
                    skip_scripts.insert(format!("{sh}/{nm}"));
                } else if let Some(sh) = shard_of(&x.file) {
                    skip_scripts.insert(sh.to_string());
                }
            }
        }
        sql::check(&mut app, &skip_scripts, &mut d);
    }
    if sort_problems(&d).0 == 0 {
        migrate::check(&app, &mut d);
    }
    let l1 = ms(t1);
    let t_assets = Instant::now();
    let has_assets = app.ui_css || app.specs.iter().any(|s| s.island.is_some());
    if sort_problems(&d).0 == 0 {
        css::prepare(&mut app);
        islands::prepare(&mut app, &mut d);
    }
    let l_assets = ms(t_assets);
    let (app_wide, bad) = sort_problems(&d);
    if app_wide > 0 {
        d.print(json);
        let n = d.error_count();
        eprintln!("kumi: {n} problem{} found", if n == 1 { "" } else { "s" });
        return Err(1);
    }
    let timing = if has_assets { format!("spec {l0} · sql {l1} · assets {l_assets}") } else { format!("spec {l0} · sql {l1}") };
    Ok(Loaded { app, timing, diags: d, bad })
}

pub(crate) fn compile(a: &Args, mode: Mode) -> i32 {
    let root = match find_root(a.dir.clone()) {
        Ok(r) => r,
        Err(e) => {
            eprintln!("kumi: {e}");
            return 2;
        }
    };
    if matches!(mode, Mode::Test | Mode::Build)
        && let Err(e) = driver::check_disk_space(&root)
    {
        eprintln!("kumi: {e}");
        return 1;
    }
    let total = Instant::now();
    let loaded = match load(&root, a.json) {
        Ok(x) => x,
        Err(code) => return code,
    };
    let _pg_test_lock = if mode == Mode::Test && loaded.app.database == spec::Database::Postgres { pg::lock_test_run() } else { None };
    if mode == Mode::Check && a.no_compile {
        loaded.diags.print(a.json);
        if a.affected {
            // Nothing is compiled either way: this says what `kumi test --affected` would run.
            match affected::of(&loaded.app, a.rest.first().map(String::as_str), affected::Asks::Check) {
                Ok(found) => found.print(&loaded.app, a.json),
                Err(e) => {
                    eprintln!("kumi: {e}");
                    return 2;
                }
            }
        }
        let shards: BTreeSet<&str> = loaded.app.specs.iter().map(|s| s.shard.as_str()).collect();
        if !loaded.bad.is_empty() {
            let n: usize = loaded.bad.values().sum();
            eprintln!("kumi check: failed · {n} problem{} found · {} · total {}", if n == 1 { "" } else { "s" }, loaded.timing, ms(total));
            return 1;
        }
        println!(
            "kumi check: ok · {} scripts in {} shards · {} · rustc skipped (--no-compile) · total {}",
            loaded.app.specs.len(),
            shards.len(),
            loaded.timing,
            ms(total)
        );
        return 0;
    }
    // A binary needs every shard. Checks and tests go on with the shards that have no
    // problem; when there is no such shard, there is nothing to go on with.
    let none_left = !loaded.app.specs.iter().any(|s| !loaded.bad.contains_key(&s.shard));
    let Loaded { app, timing, diags, mut bad } = match mode == Mode::Build || none_left {
        true => match loaded.whole_app(a.json) {
            Ok((app, timing)) => Loaded { app, timing, diags: Diags::default(), bad: BTreeMap::new() },
            Err(code) => return code,
        },
        false => loaded,
    };
    diags.print(a.json);
    let mut d = Diags::default();
    let t2 = Instant::now();
    // After `--affected` stands what to compare with, not a filter.
    let norm_filters: Vec<String> = a.rest.iter().filter(|_| !a.affected).map(|f| normalize_test_filter(f)).collect();
    let mut opts = Opts { release: a.release, fresh: a.fresh, filter: norm_filters.first().cloned(), skip: bad.keys().cloned().collect(), only: None };
    if a.affected {
        let asks = if mode == Mode::Check { affected::Asks::Check } else { affected::Asks::Test };
        match affected::narrow(&app, a.rest.first().map(String::as_str), asks, a.json, &mut opts) {
            Ok(true) => {}
            Ok(false) if bad.is_empty() => {
                println!("kumi {}: ok · nothing to run, the app passes the checks · {timing} · total {}", a.cmd, ms(total));
                return 0;
            }
            Ok(false) => {
                eprintln!("kumi {}: failed · {} problem{} found", a.cmd, diags.error_count(), if diags.error_count() == 1 { "" } else { "s" });
                return 1;
            }
            Err(e) => {
                eprintln!("kumi: {e}");
                return 2;
            }
        }
    }
    // Several filters: the tests any of them picks, run in passes over the same build.
    let passes = if mode == Mode::Test { union_passes(&norm_filters, &app, &opts) } else { Vec::new() };
    // While the compiled tests are built, the interpreter runs the same tests of the shards
    // that are about to run, and says what it saw: preliminary, never the verdict.
    let mut detail = driver::Detail::default();
    let (ran, interpreted) = std::thread::scope(|scope| {
        let (tx, rx) = std::sync::mpsc::channel();
        let started = std::sync::atomic::AtomicBool::new(false);
        let (app, bad, filter, json, fresh) = (&app, &bad, opts.filter.as_deref(), a.json, a.fresh);
        let early = |shards: &[String]| {
            let (shards, tx) = (shards.to_vec(), tx.clone());
            started.store(true, std::sync::atomic::Ordering::Relaxed);
            scope.spawn(move || {
                let _ = tx.send(quick::preliminary(app, &shards, filter, bad, json, fresh));
            });
        };
        let compiling = Instant::now();
        let ran = match passes.is_empty() {
            true => driver::run_with(app, mode, &opts, &mut d, &mut detail, if opts.only.is_none() { Some(&early) } else { None }),
            false => run_passes(app, mode, &passes, &mut d, &mut detail),
        };
        // The verdict is in. An interpreter that is still running gets as long again as the
        // compiled tests took (it is usually done long before them), and is then stopped:
        // `kumi test` does not wait for a preliminary result.
        let interpreted = match started.load(std::sync::atomic::Ordering::Relaxed) {
            false => None,
            true => match rx.recv_timeout(compiling.elapsed().max(std::time::Duration::from_millis(250))) {
                Ok(got) => got,
                Err(_) => {
                    interp::stop();
                    rx.recv().ok().flatten()
                }
            },
        };
        (ran, interpreted)
    });
    // Schemas that test binaries of a Postgres app left in the server go with them.
    pg::sweep_tests();
    // Problems found while generating a shard's code are that shard's too.
    d.print(a.json);
    // Where both engines have a result for a test, they must agree.
    if let Some(got) = &interpreted {
        let mut differ = Diags::default();
        quick::disagreements(got, &detail, &mut differ);
        differ.print(a.json);
    }
    for (shard, n) in sort_problems(&d).1 {
        *bad.entry(shard).or_insert(0) += n;
    }
    let verb = match mode {
        Mode::Check => "check",
        Mode::Test => "test",
        Mode::Build => "build",
    };
    // `others`: whether any other shard went on.
    let skipped = |bad: &BTreeMap<String, usize>, others: bool| {
        for (shard, n) in bad {
            let what = if mode == Mode::Test { "checked further or tested" } else { "checked further" };
            eprintln!(
                "kumi: shard `{shard}` was skipped: {n} problem{} in it (above), so it was not {what}.{}",
                if *n == 1 { "" } else { "s" },
                if others { " The other shards were." } else { "" }
            );
        }
    };
    let report = match ran {
        Ok(r) => r,
        Err(e) => {
            if !e.is_empty() {
                // What the interpreter has printed above is not printed again.
                let e = match &interpreted {
                    Some(got) if !a.json => quick::said_once(got, &e),
                    _ => e.clone(),
                };
                eprintln!("{}", e.trim_end());
            }
            // A filter that named a skipped shard has said all there is to say, and a build has no other shards to speak of.
            if mode != Mode::Build && !e.starts_with("kumi: nothing was run") {
                skipped(&bad, app.specs.iter().any(|s| !bad.contains_key(&s.shard)));
            }
            eprintln!("kumi: failed");
            return 1;
        }
    };
    driver::prune_after(&root, report.built);
    let scripts = app.specs.iter().filter(|s| !bad.contains_key(&s.shard) && opts.takes(&s.shard, &s.name)).count();
    let shards = opts.only.as_ref().map_or(report.shards, |_| report.tests_run + report.tests_cached);
    // Every shard had a problem: there is no "rest of the app" to report on.
    if shards == 0 && !bad.is_empty() {
        let n: usize = bad.values().sum();
        eprintln!("kumi: {n} problem{} found", if n == 1 { "" } else { "s" });
        return 1;
    }
    let state = match bad.len() {
        0 => "ok".to_string(),
        n => format!("failed · {n} shard{} skipped ({})", if n == 1 { "" } else { "s" }, bad.keys().cloned().collect::<Vec<_>>().join(", ")),
    };
    let mut line = format!(
        "kumi {verb}: {state} · {scripts} scripts in {shards} shards · {timing} · rustc {} ({} units compiled, {} cached)",
        ms(t2),
        report.built,
        report.cached
    );
    if mode == Mode::Test {
        line.push_str(&format!(" · {} tests passed ({} shards run, {} unchanged)", report.tests_passed, report.tests_run, report.tests_cached));
    }
    line.push_str(&format!(" · total {}", ms(total)));
    if mode == Mode::Test && bad.is_empty() && opts.only.is_none() && norm_filters.is_empty() {
        line.push_str(" (checks, routes, scans, migrations included)");
    }
    if !bad.is_empty() {
        skipped(&bad, shards > 0);
        eprintln!("{line}");
        return 1;
    }
    println!("{line}");
    if mode == Mode::Check && !a.json && dev_binary_is_stale(&root, &app) {
        println!("note: .kumi/dev/{} is older than your latest changes (run `kumi build` before restarting it)", app.name);
    }
    if mode == Mode::Test && !a.json && !norm_filters.is_empty() && !app.helper_tests.is_empty() {
        let norm: Vec<String> = a.rest.iter().map(|f| normalize_test_filter(f)).collect();
        let touches_helpers = norm.iter().any(|f| {
            f == "helpers"
                || f.starts_with("helpers/")
                || app.helper_tests.iter().any(|(stem, _, fns)| stem.contains(f.as_str()) || fns.iter().any(|n| n.contains(f.as_str())))
        });
        if !touches_helpers {
            println!("note: helper unit tests were not run under this filter (run `kumi test helpers` or `kumi test`)");
        }
    }
    if let Some(b) = &report.binary {
        // A release says what is in it: the manifest next to the binary. (The binary's path stays the last line.)
        if a.release {
            match release::write(&app, &report, b) {
                Ok(m) => println!("{}", m.display()),
                Err(e) => {
                    eprintln!("kumi: the binary was built, but its manifest could not be written: {e}");
                    return 1;
                }
            }
        }
        println!("{}", b.display());
    }
    0
}

/// True when `.kumi/dev/<app.name>` already exists on disk and at least one app source file
/// has changed since its last build (so restarting the dev binary directly
/// would run stale code until `kumi build` is run).
fn dev_binary_is_stale(root: &Path, app: &spec::App) -> bool {
    let bin = root.join(".kumi").join("dev").join(&app.name);
    let Ok(bin_mtime) = std::fs::metadata(&bin).and_then(|m| m.modified()) else {
        return false;
    };
    // Older builds have no checkout-local timestamp.
    let built = std::fs::metadata(driver::dev_build_stamp(root, &app.name)).and_then(|m| m.modified()).unwrap_or(bin_mtime);
    let newer = |p: &Path| std::fs::metadata(p).and_then(|m| m.modified()).is_ok_and(|t| t > built);
    let schema_file = app.written.get("schema").and_then(|v| v.as_str()).unwrap_or("schema.sql");
    if newer(&root.join("schema"))
        || spec::schema_parts(root).is_ok_and(|parts| parts.iter().any(|p| newer(p)))
        || newer(&root.join("kumi.toml"))
        || newer(&root.join(schema_file))
        || newer(&root.join("types.toml"))
        || newer(&root.join("layouts/error.html"))
    {
        return true;
    }
    for s in &app.specs {
        if newer(&s.dir.join("spec.toml"))
            || newer(&s.dir.join("body.rs"))
            || newer(&s.dir.join("view.html"))
            || s.queries.iter().any(|q| q.shared_source.as_ref().is_some_and(|(path, _)| newer(&root.join(path))))
        {
            return true;
        }
    }
    for (stem, _) in &app.helpers {
        if newer(&root.join("helpers").join(format!("{stem}.rs"))) {
            return true;
        }
    }
    for name in app.layouts.keys() {
        if newer(&root.join("layouts").join(format!("{name}.html"))) {
            return true;
        }
    }
    for fname in app.partials.keys() {
        if newer(&root.join("partials").join(fname)) {
            return true;
        }
    }
    for (_, path, _) in &app.statics {
        if newer(path) {
            return true;
        }
    }
    false
}

/// Accept diagnostic/file paths as test filters: `scripts/ingest/read_page`,
/// `./scripts/ingest/read_page/spec.toml`, or `helpers/dk_test.rs` become `ingest/read_page` / `helpers/dk`.
fn normalize_test_filter(raw: &str) -> String {
    let mut s = raw.trim().trim_start_matches("./").trim_end_matches('/');
    if let Some(rest) = s.strip_prefix("scripts/") {
        s = rest;
        for tail in ["/spec.toml", "/body.rs", "/view.html", "/head.html", "/island.ts", "/island.tsx"] {
            if let Some(prefix) = s.strip_suffix(tail) {
                s = prefix;
                break;
            }
        }
    } else if let Some(rest) = s.strip_prefix("helpers/") {
        let stem = rest.strip_suffix("_test.rs").or_else(|| rest.strip_suffix(".rs")).unwrap_or(rest);
        return format!("helpers/{stem}");
    }
    s.to_string()
}

/// The passes that run the union of several test filters, or none for one filter or none.
/// Whole shards run together in one pass; each other filter (`<shard>/<script>`, part of a
/// test name) is a pass of its own, left out when a whole shard named beside it holds it.
fn union_passes(filters: &[String], app: &spec::App, base: &Opts) -> Vec<Opts> {
    if filters.len() < 2 {
        return Vec::new();
    }
    let is_shard = |f: &str| app.specs.iter().any(|s| s.shard == f) || (!app.helper_tests.is_empty() && f == "helpers");
    let whole: BTreeSet<String> = filters.iter().filter(|f| is_shard(f)).cloned().collect();
    let mut passes = Vec::new();
    let pass =
        |filter: Option<String>, only: Option<BTreeSet<String>>| Opts { release: base.release, fresh: base.fresh, filter, skip: base.skip.clone(), only };
    if !whole.is_empty() {
        passes.push(pass(None, Some(whole.clone())));
    }
    let mut seen = BTreeSet::new();
    for f in filters.iter().filter(|f| !is_shard(f)) {
        let in_whole = f.split_once('/').is_some_and(|(shard, _)| whole.contains(shard));
        if !in_whole && seen.insert(f.clone()) {
            passes.push(pass(Some(f.clone()), None));
        }
    }
    passes
}

/// Runs each pass of a union of filters and adds up what they did. A pass that finds nothing
/// to run, or fails, fails the whole run, with its own message.
fn run_passes(app: &spec::App, mode: Mode, passes: &[Opts], d: &mut Diags, detail: &mut driver::Detail) -> Result<driver::Report, String> {
    let mut total = driver::Report::default();
    let mut errors = Vec::new();
    for opts in passes {
        match driver::run_with(app, mode, opts, d, detail, None) {
            Ok(r) => {
                total.built += r.built;
                // A later pass finds the units an earlier one compiled.
                total.cached = total.cached.max(r.cached);
                total.tests_run += r.tests_run;
                total.tests_cached += r.tests_cached;
                total.tests_passed += r.tests_passed;
                total.shards = total.shards.max(r.shards);
                for s in r.skipped {
                    if !total.skipped.contains(&s) {
                        total.skipped.push(s);
                    }
                }
            }
            Err(e) => errors.push(e),
        }
    }
    match errors.is_empty() {
        true => Ok(total),
        false => Err(errors.join("\n")),
    }
}

/// `kumi test --quick [filter...]`: one check, one interpreter pass over the union of filters,
/// and one summary.
fn quick_union(a: &Args) -> i32 {
    if a.affected {
        return quick::quick(a);
    }
    let norm: Vec<String> = a.rest.iter().map(|f| normalize_test_filter(f)).collect();
    let one = Args { rest: norm, ..a.clone() };
    quick::quick(&one)
}

/// `kumi serve: building 2 of 3 shards before it can start...`, with the runtime and its
/// dependencies named when they are built too.
fn building_line(b: &driver::Building) -> String {
    let mut parts = Vec::new();
    if b.deps {
        parts.push("the runtime's dependencies (SQLite: once per machine, the slow part)".to_string());
    }
    if b.runtime {
        parts.push("the runtime".to_string());
    }
    if b.shards > 0 {
        parts.push(format!("{} of {} shard{}", b.shards, b.of, if b.of == 1 { "" } else { "s" }));
    }
    format!("kumi serve: building {} before it can start...", parts.join(", "))
}

fn say_building(b: &driver::Building) {
    eprintln!("{}", building_line(b));
}

/// `kumi replay <call id>`: run a recorded call again, never on the database it ran on.
fn replay(a: &Args) -> i32 {
    let fail = |msg: String| {
        eprintln!("kumi: {msg}");
        1
    };
    let Some(id) = a.rest.first().and_then(|id| id.parse::<i64>().ok()).filter(|id| *id > 0 && a.rest.len() == 1) else {
        eprintln!(
            "kumi: replay needs the id of one recorded call\n  fix: kumi replay 1234 (the dashboard's Calls page lists the calls that were recorded, with their ids)"
        );
        return 2;
    };
    let root = match find_root(a.dir.clone()) {
        Ok(r) => r,
        Err(e) => {
            eprintln!("kumi: {e}");
            return 2;
        }
    };
    let (app, _) = match load(&root, a.json).and_then(|l| l.whole_app(a.json)) {
        Ok(x) => x,
        Err(code) => return code,
    };
    // The compiled script runs the call, as the server ran it. With --quick the interpreter
    // does, and nothing is built.
    let bin = if a.quick {
        None
    } else {
        let mut d = Diags::default();
        let mut detail = driver::Detail { before_build: if a.json { None } else { Some(say_building) }, ..Default::default() };
        let opts = Opts { release: a.release, fresh: a.fresh, filter: None, skip: BTreeSet::new(), only: None };
        let report = match driver::run_with(&app, Mode::Build, &opts, &mut d, &mut detail, None) {
            Ok(r) => r,
            Err(e) => {
                d.print(a.json);
                eprintln!("{}", e.trim_end());
                return 1;
            }
        };
        let Some(bin) = report.binary else { return 1 };
        Some(bin)
    };
    // Where the call runs again: never where it ran. `Kept` says what to remove afterwards.
    enum Kept {
        Nothing,
        File(PathBuf),
        Env(env::Env),
    }
    let (db, kept): (std::ffi::OsString, Kept) = match (&a.db, app.database) {
        // A SQLite file somebody names (a copy of production's, say) is not written to
        // either: the call runs on a snapshot of it.
        (Some(file), spec::Database::Sqlite) => {
            let src = PathBuf::from(file);
            if !src.is_file() {
                return fail(format!("{file} is not a database file\n  fix: --db names a SQLite file that holds the call log with call {id}"));
            }
            let copy = std::env::temp_dir().join(format!("kumi-replay-{}-{:x}.db", std::process::id(), kumi_rt::run::fresh_seed()));
            let snap = rusqlite::Connection::open_with_flags(&src, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_URI)
                .and_then(|c| c.busy_timeout(std::time::Duration::from_secs(10)).and_then(|()| c.execute("VACUUM INTO ?1", [copy.to_string_lossy().as_ref()])));
            if let Err(e) = snap {
                let _ = std::fs::remove_file(&copy);
                return fail(format!("{file} could not be copied: {e}"));
            }
            (copy.clone().into_os_string(), Kept::File(copy))
        }
        // A PostgreSQL database somebody names is taken to be a copy, as the option says.
        (Some(url), spec::Database::Postgres) => (url.into(), Kept::Nothing),
        // Otherwise: a snapshot of the environment, as `kumi env copy` makes one.
        (None, _) => {
            let name = format!("replay-{}", std::process::id());
            let snap = match env::snapshot(&root, a.env.as_deref(), &name) {
                Ok(e) => e,
                Err(e) => return fail(format!("the environment's database could not be copied to replay on: {e}")),
            };
            let db: std::ffi::OsString = match app.database {
                spec::Database::Sqlite => snap.sqlite().into_os_string(),
                spec::Database::Postgres => match pg::dev_database(&app, snap.slug.as_deref(), false) {
                    Ok(url) => url.into(),
                    Err(p) => {
                        let _ = env::drop_snapshot(&root, &snap);
                        return fail(format!("{}\n  fix: {}", p.msg, p.fix));
                    }
                },
            };
            (db, Kept::Env(snap))
        }
    };
    let ran = match bin {
        None => {
            let said = replay_quick(&app, &db.to_string_lossy(), id, a.json);
            match &said {
                Ok(report) => print!("{report}"),
                Err(why) => eprintln!("kumi: {why}"),
            }
            Ok(said.is_ok())
        }
        Some(bin) => std::process::Command::new(bin)
            .current_dir(&root)
            .env("KUMI_DEV", "1")
            .env("KUMI_DB", &db)
            .env("KUMI_REPLAY", if a.json { format!("{id}:json") } else { id.to_string() })
            // Nothing leaves this machine: a request to another server is answered as its host
            // declares for tests, and the secrets such requests would carry are not asked for.
            .env("KUMI_HTTP", "off")
            // The copy is not migrated, seeded or recorded into: one call runs on it, and it goes.
            .env_remove("KUMI_RECORD")
            .env_remove("KUMI_CALL_LOG")
            .env_remove("KUMI_SEED")
            .status()
            .map(|status| status.success()),
    };
    match kept {
        Kept::Nothing => {}
        Kept::File(copy) => {
            for ext in ["", "-wal", "-shm"] {
                let _ = std::fs::remove_file(format!("{}{ext}", copy.display()));
            }
        }
        Kept::Env(snap) => {
            if let Err(e) = env::drop_snapshot(&root, &snap) {
                eprintln!("kumi: the snapshot `{}` could not be removed: {e}\n  fix: kumi env remove {}", snap.name, snap.name);
            }
        }
    }
    match ran {
        Ok(true) => 0,
        Ok(false) => 1,
        Err(e) => fail(format!("the app could not be started: {e}")),
    }
}

/// `kumi replay --quick`: the recorded call in the interpreter, in this process, on the
/// same copy and under the same connection that writes down what is asked of it and
/// never commits.
fn replay_quick(app: &spec::App, db: &str, id: i64, json: bool) -> Result<String, String> {
    use kumi_rt::db::Conn;
    use kumi_rt::replay::{Report, Traced};
    let mut conn: Box<dyn Conn> = match app.database {
        spec::Database::Sqlite => Box::new(kumi_rt::sqlite::Sqlite::open(db).map_err(|e| format!("{db}: {}", e.0))?),
        spec::Database::Postgres => {
            kumi_rt::postgres::backend(db, &[])?.connect().map_err(|e| format!("the database to replay on cannot be opened: {}", e.0))?
        }
    };
    // What is refused is said as an object too, with `--json`.
    let refused = |why: String, call: Option<&kumi_rt::replay::Recorded>| {
        if json {
            println!("{}", kumi_rt::replay::refused_json(id, &why, call));
        }
        why
    };
    let call = kumi_rt::replay::load(&mut *conn, id).map_err(|why| refused(why, None))?;
    if let Some(why) = kumi_rt::replay::refusal(&call) {
        return Err(refused(why, Some(&call)));
    }
    let Some(s) = app.specs.iter().find(|s| s.id == call.script) else {
        return Err(format!("call {id} was of `{}`, and the app has no such script now", call.script));
    };
    let record = kumi_rt::json::parse(call.input.as_deref().unwrap_or("")).map_err(|e| format!("the recorded input of call {id} cannot be read: {e}"))?;
    // The route as the runtime writes one: its names live as long as the process.
    let leak = |text: &str| -> &'static str { Box::leak(text.to_string().into_boxed_str()) };
    let path: Vec<kumi_rt::server::Seg> = s
        .path
        .iter()
        .map(|seg| match seg {
            spec::Seg::Lit(l) => kumi_rt::server::Seg::Lit(leak(l)),
            spec::Seg::Param(p) => kumi_rt::server::Seg::Param(leak(p)),
        })
        .collect();
    let (req, actor) = kumi_rt::replay::request_to(&s.method, &path, &record);
    let html = req.wants_html();
    // A job's run: its payload, and nobody calling.
    let job = call.kind == "job";
    let payload = record.get("payload").filter(|_| job).map(|p| p.to_text());
    let actor = if job { None } else { actor };
    let mut traced = Traced::new(&mut *conn);
    let one = {
        let mut env = kumi_rt::run::Env {
            conn: &mut traced,
            now_ms: call.at_ms,
            seed: call.seed.unwrap_or(0) as u64,
            job: None,
            body: &req.body,
            meta: None,
            cookies: &[],
            api_key: None,
            auth_refused: None,
        };
        kumi_rt::replay::sending_nothing(|| interp::call_once(app, s, &mut env, &req, actor, html, payload.as_deref()))
    };
    traced.undo();
    let (steps, changed) = (std::mem::take(&mut traced.steps), traced.changed);
    let one = one.map_err(|why| {
        refused(format!("the interpreter does not run `{}`: {why}\n  fix: kumi replay {id} (without --quick) runs the compiled script", s.id), Some(&call))
    })?;
    let report = Report { call, status: one.status, error: one.error, answer: one.shown, same_answer: None, steps, changed };
    Ok(if json { format!("{}\n", report.json()) } else { report.text() })
}

fn prepare_serve_cmd(root: &Path, a: &Args, fresh: bool, reloading: bool) -> Result<(std::process::Command, spec::App), i32> {
    let (app, _) = load(root, a.json).and_then(|l| l.whole_app(a.json))?;
    let mut d = Diags::default();
    // A build that is not in the cache takes seconds to a minute, and the app prints nothing
    // until it listens: say what is being built first. On standard error, and not in --json.
    let mut detail = driver::Detail { before_build: if a.json { None } else { Some(say_building) }, ..Default::default() };
    let opts = Opts { release: a.release, fresh, filter: None, skip: BTreeSet::new(), only: None };
    let report = match driver::run_with(&app, Mode::Build, &opts, &mut d, &mut detail, None) {
        Ok(r) => r,
        Err(e) => {
            d.print(a.json);
            eprintln!("{}", e.trim_end());
            return Err(1);
        }
    };
    let Some(bin) = report.binary else { return Err(1) };
    // The environment to run in: the default one keeps its state in .kumi, a named one
    // (`--env`) in a folder of its own under it.
    let env = match env::resolve(root, a.env.as_deref()) {
        Ok(e) => e,
        Err(e) => {
            eprintln!("kumi: {e}");
            return Err(2);
        }
    };
    let state = env.dir.clone();
    let fixture_names: Vec<String> =
        a.fixtures.as_deref().map(|raw| raw.split(',').map(str::trim).filter(|s| !s.is_empty()).map(str::to_string).collect()).unwrap_or_default();
    for fx in &fixture_names {
        if !app.fixtures.contains_key(fx) {
            let have: Vec<&str> = app.fixtures.keys().map(String::as_str).collect();
            let hint = if have.is_empty() { "kumi.toml has no [fixtures] entries".to_string() } else { format!("available fixtures: {}", have.join(", ")) };
            eprintln!("kumi serve: unknown fixture `{fx}`\n  fix: {hint}");
            return Err(2);
        }
    }
    let fixtures_key = fixture_names.join(",");
    let prev_fixtures = std::fs::read_to_string(state.join("dev.fixtures")).ok().unwrap_or_default();
    let fixtures_changed = !reloading && !fixture_names.is_empty() && prev_fixtures.trim() != fixtures_key;
    let want = env::stamp(&app.schema, app.seed.as_deref(), root);
    let built_from = std::fs::read_to_string(state.join("dev.schema")).ok();
    let changed = built_from.as_deref().map(|built| env::changed_since(built, &want));
    let why = match (&changed, fresh, fixtures_changed) {
        (_, true, _) => Some("--fresh".to_string()),
        (_, _, true) => Some(format!("--fixtures {fixtures_key}")),
        (Some(c), _, _) if !c.rebuilds.is_empty() => Some(format!("{} changed", c.rebuilds.join(" and "))),
        _ => None,
    };
    let mut rebuild = why.is_some() || built_from.is_none();
    let mut applied_additive: Option<usize> = None;
    // Additive schema changes on SQLite (new tables, new columns with defaults/NULL, indexes)
    // are applied in place inside a transaction so developer rows survive schema.sql edits.
    if rebuild
        && !fresh
        && !fixtures_changed
        && built_from.is_some()
        && app.database == spec::Database::Sqlite
        && env.sqlite().is_file()
        && let Ok(Some(n)) = migrate::apply_dev_sqlite(&env.sqlite(), &app.schema, &migrate::load(root))
    {
        rebuild = false;
        applied_additive = Some(n);
    }
    if !a.json {
        if let Some(n) = applied_additive {
            eprintln!(
                "kumi serve: {} changed: applied {n} additive change{} to the development database in place, keeping its rows",
                changed.as_ref().map(|c| c.rebuilds.join(" and ")).unwrap_or_else(|| "schema.sql".into()),
                if n == 1 { "" } else { "s" }
            );
        } else {
            match (&why, &changed) {
                (Some(why), Some(_)) => {
                    eprintln!("kumi serve: {why}: the development database is made again from the seed, and the rows it held are gone")
                }
                (None, Some(c)) => {
                    eprintln!("kumi serve: the development database is kept, with its rows: schema.sql and the migrations are as they were when it was made");
                    if c.seed {
                        eprintln!(
                            "kumi serve: the seed file changed since then, and its new rows are not in the database: `kumi serve --fresh` makes it again from the seed (the rows it holds now are then gone)"
                        );
                    }
                }
                _ => {}
            }
        }
    }
    if !a.json && !a.watch {
        eprintln!(
            "kumi serve: this serves the app as it is now: after a change, stop it (Ctrl-C) and run `kumi serve` again (or pass `--watch` to auto-reload)"
        );
    }
    let explicit_db = if a.env.is_none() { kumi_rt::run::env_kumi("KUMI_DB").filter(|v| !v.is_empty()).map(std::ffi::OsString::from) } else { None };
    let db = match (explicit_db, app.database) {
        (Some(custom), _) => custom,
        (None, spec::Database::Sqlite) => {
            if rebuild {
                for ext in ["db", "db-wal", "db-shm"] {
                    let _ = std::fs::remove_file(state.join(format!("dev.{ext}")));
                }
            }
            state.join("dev.db").into_os_string()
        }
        (None, spec::Database::Postgres) => match pg::dev_database(&app, env.slug.as_deref(), rebuild) {
            Ok(url) => url.into(),
            Err(p) => {
                eprintln!("kumi: {}\n  fix: {}", p.msg, p.fix);
                return Err(1);
            }
        },
    };
    let mut cmd = std::process::Command::new(bin);
    let shown = match app.database {
        spec::Database::Sqlite => env.sqlite().strip_prefix(root).unwrap_or(&env.sqlite()).display().to_string(),
        spec::Database::Postgres => format!("schema {}", pg::env_schema(&app.name, root, env.slug.as_deref())),
    };
    if let Err(e) = env.prepare(root, &mut cmd, &shown, rebuild || (app.database == spec::Database::Sqlite && !env.sqlite().exists()), reloading) {
        eprintln!("kumi: {e}");
        return Err(1);
    }
    if rebuild || applied_additive.is_some() || built_from.as_deref().is_some_and(|b| !b.contains(' ')) {
        let _ = std::fs::write(state.join("dev.schema"), &want);
    }
    cmd.current_dir(root).env("KUMI_DEV", "1").env("KUMI_DB", &db);
    if let Some(addr) = a.addr.clone().or_else(|| a.port.map(|p| format!("127.0.0.1:{p}"))) {
        cmd.env("KUMI_ADDR", addr);
    }
    let static_dir = root.join("static");
    if static_dir.is_dir() && std::env::var_os("KUMI_DEV_STATIC").is_none() {
        cmd.env("KUMI_DEV_STATIC", static_dir);
    }
    if kumi_rt::run::env_kumi("KUMI_FILES").is_none() {
        let files = std::fs::canonicalize(&state).unwrap_or_else(|_| state.clone()).join("files");
        if rebuild {
            let _ = std::fs::remove_dir_all(&files);
        }
        cmd.env("KUMI_FILES", files);
    }
    // (A release run here has the call log when it asked for it: `[ops] call_log`.)
    let logs_calls = !a.release || app.ops.logs_calls();
    if logs_calls && std::env::var_os("KUMI_RECORD").is_none() {
        cmd.env("KUMI_RECORD", "errors");
    }
    if app.database == spec::Database::Postgres
        && let Ok(me) = std::env::current_exe()
    {
        cmd.env("KUMI_REPLAY_BY", format!("{}\t{}", me.display(), env.slug.as_ref().map_or("", |_| env.name.as_str())));
    }
    if logs_calls && std::env::var_os("KUMI_CALL_LOG").is_none() {
        cmd.env("KUMI_CALL_LOG", "1");
    }
    if !fixture_names.is_empty() {
        let mut combined = String::new();
        if let Some(seed_sql) = &app.seed {
            combined.push_str(seed_sql);
            combined.push('\n');
        }
        for fx in &fixture_names {
            if let Some(sql) = app.fixtures.get(fx) {
                combined.push_str(sql);
                combined.push('\n');
            }
        }
        let _ = std::fs::create_dir_all(&state);
        let seed_path = state.join("seed_with_fixtures.sql");
        if let Err(e) = std::fs::write(&seed_path, &combined) {
            eprintln!("kumi serve: cannot write {}: {e}", seed_path.display());
            return Err(1);
        }
        let _ = std::fs::write(state.join("dev.fixtures"), &fixtures_key);
        cmd.env("KUMI_SEED", seed_path);
    } else if app.seed.is_some() {
        let seed_file = std::fs::read_to_string(root.join("kumi.toml"))
            .ok()
            .and_then(|t| t.parse::<toml::Table>().ok())
            .and_then(|t| t.get("seed").and_then(|v| v.as_str()).map(str::to_string));
        if let Some(f) = seed_file {
            cmd.env("KUMI_SEED", root.join(f));
        }
        let _ = std::fs::remove_file(state.join("dev.fixtures"));
    }
    Ok((cmd, app))
}

fn watch_stamp(root: &Path) -> Vec<(PathBuf, u64, u128)> {
    let mut out = Vec::new();
    let mut push_file = |p: PathBuf| {
        if let Ok(m) = std::fs::metadata(&p)
            && m.is_file()
        {
            let mtime = m.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_nanos());
            out.push((p, m.len(), mtime));
        }
    };
    for top in ["kumi.toml", "schema.sql", "seed.sql"] {
        push_file(root.join(top));
    }
    for path in spec::schema_parts(root).unwrap_or_default() {
        push_file(path);
    }
    // Note: `static/` is omitted from watch_stamp because `kumi serve` sets `KUMI_DEV_STATIC`
    // and serves `/static/*` live from disk (0 ms CSS/JS/asset edit loop with zero rebuild).
    let mut dirs = vec![root.join("scripts"), root.join("migrations"), root.join("layouts"), root.join("partials"), root.join("helpers")];
    while let Some(dir) = dirs.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else { continue };
        for entry in entries.flatten() {
            let p = entry.path();
            if p.is_dir() {
                dirs.push(p);
            } else {
                push_file(p);
            }
        }
    }
    out.sort();
    out
}

fn stop_child(child: &mut std::process::Child) {
    // Closing the piped stdin wakes the child's KUMI_DESKTOP_STDIN_WATCH thread immediately.
    drop(child.stdin.take());
    #[cfg(unix)]
    {
        let pid = child.id().to_string();
        let _ = std::process::Command::new("kill").args(["-TERM", &pid]).status();
    }
    let deadline = Instant::now() + std::time::Duration::from_secs(3);
    while Instant::now() < deadline {
        if child.try_wait().ok().flatten().is_some() {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    let _ = child.kill();
    let _ = child.wait();
}

fn spawn_watched(cmd: &mut std::process::Command) -> std::io::Result<std::process::Child> {
    // Bind the dev server's lifetime to this watcher via stdin EOF so even SIGKILL on
    // `kumi serve --watch` tears down the child cleanly instead of leaving an orphan on the port.
    cmd.env("KUMI_DESKTOP_STDIN_WATCH", "1").stdin(std::process::Stdio::piped()).spawn()
}

fn stop_serve(root: &Path, a: &Args) -> i32 {
    let env = match env::resolve(root, a.env.as_deref()) {
        Ok(e) => e,
        Err(e) => {
            eprintln!("kumi: {e}");
            return 2;
        }
    };
    let pid_file = env.dir.join("serve.pid");
    let Ok(raw) = std::fs::read_to_string(&pid_file) else {
        if !a.json {
            println!("kumi serve: no server is running for environment `{}`", env.name);
        }
        return 0;
    };
    let Ok(pid) = raw.trim().parse::<u32>() else {
        let _ = std::fs::remove_file(&pid_file);
        return 0;
    };
    #[cfg(unix)]
    {
        let pid_s = pid.to_string();
        let alive = std::process::Command::new("kill").args(["-0", &pid_s]).status().is_ok_and(|s| s.success());
        if !alive {
            let _ = std::fs::remove_file(&pid_file);
            if !a.json {
                println!("kumi serve: no server is running for environment `{}` (cleaned up stale pid {pid})", env.name);
            }
            return 0;
        }
        let _ = std::process::Command::new("kill").args(["-TERM", &pid_s]).status();
        let deadline = Instant::now() + std::time::Duration::from_secs(3);
        while Instant::now() < deadline {
            if !std::process::Command::new("kill").args(["-0", &pid_s]).status().is_ok_and(|s| s.success()) {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(30));
        }
        if std::process::Command::new("kill").args(["-0", &pid_s]).status().is_ok_and(|s| s.success()) {
            let _ = std::process::Command::new("kill").args(["-KILL", &pid_s]).status();
        }
    }
    #[cfg(not(unix))]
    {
        let _ = std::process::Command::new("taskkill").args(["/PID", &pid.to_string(), "/F"]).status();
    }
    let _ = std::fs::remove_file(&pid_file);
    if !a.json {
        println!("kumi serve: stopped server (pid {pid}) for environment `{}`", env.name);
    }
    0
}

fn serve(a: &Args) -> i32 {
    let root = match find_root(a.dir.clone()) {
        Ok(r) => r,
        Err(e) => {
            eprintln!("kumi: {e}");
            return 2;
        }
    };
    if a.stop {
        return stop_serve(&root, a);
    }
    let pid_file = env::resolve(&root, a.env.as_deref()).ok().map(|e| e.dir.join("serve.pid"));
    let (mut cmd, _) = match prepare_serve_cmd(&root, a, a.fresh, false) {
        Ok(x) => x,
        Err(code) => return code,
    };
    if let Some(pf) = &pid_file {
        if let Some(parent) = pf.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let _ = std::fs::write(pf, format!("{}\n", std::process::id()));
    }
    if a.watch {
        if !a.json {
            eprintln!("kumi serve: watching app files for changes (stop with Ctrl-C)");
        }
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let stop_sig = stop.clone();
        let _ = kumi_rt::signals::on_stop(move || stop_sig.store(true, std::sync::atomic::Ordering::Release));
        let mut stamp = watch_stamp(&root);
        let mut child = match spawn_watched(&mut cmd) {
            Ok(c) => c,
            Err(e) => {
                eprintln!("kumi: cannot start the app: {e}");
                if let Some(pf) = &pid_file {
                    let _ = std::fs::remove_file(pf);
                }
                return 1;
            }
        };
        while !stop.load(std::sync::atomic::Ordering::Acquire) {
            std::thread::sleep(std::time::Duration::from_millis(200));
            if stop.load(std::sync::atomic::Ordering::Acquire) {
                break;
            }
            let now_stamp = watch_stamp(&root);
            if now_stamp != stamp {
                stamp = now_stamp;
                if !a.json {
                    eprintln!("kumi serve: change detected, rebuilding...");
                }
                match prepare_serve_cmd(&root, a, false, true) {
                    Ok((mut next_cmd, _)) => {
                        stop_child(&mut child);
                        match spawn_watched(&mut next_cmd) {
                            Ok(c) => {
                                child = c;
                                if !a.json {
                                    eprintln!("kumi serve: restarted");
                                }
                            }
                            Err(e) => {
                                eprintln!("kumi: cannot restart the app: {e}");
                                if let Some(pf) = &pid_file {
                                    let _ = std::fs::remove_file(pf);
                                }
                                return 1;
                            }
                        }
                    }
                    Err(_) => {
                        if !a.json {
                            eprintln!("kumi serve: build failed — keeping the previous server running until the error is fixed");
                        }
                    }
                }
            } else if let Ok(Some(status)) = child.try_wait() {
                if !status.success() && !a.json {
                    eprintln!("kumi serve: server exited ({status}); waiting for a file change to rebuild...");
                }
                // Wait for the next edit or shutdown signal.
                while !stop.load(std::sync::atomic::Ordering::Acquire) {
                    std::thread::sleep(std::time::Duration::from_millis(200));
                    let next_stamp = watch_stamp(&root);
                    if next_stamp != stamp {
                        stamp = next_stamp;
                        if let Ok((mut next_cmd, _)) = prepare_serve_cmd(&root, a, false, true)
                            && let Ok(c) = spawn_watched(&mut next_cmd)
                        {
                            child = c;
                            break;
                        }
                    }
                }
            }
        }
        stop_child(&mut child);
        if let Some(pf) = &pid_file {
            let _ = std::fs::remove_file(pf);
        }
        return 0;
    }
    // The app takes this process's place, so that stopping `kumi serve` by its process id
    // stops the app, and nothing is left listening on the port.
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        let e = cmd.exec();
        eprintln!("kumi: cannot start the app: {e}");
        1
    }
    #[cfg(not(unix))]
    match cmd.status() {
        Ok(s) => s.code().unwrap_or(1),
        Err(e) => {
            eprintln!("kumi: cannot start the app: {e}");
            1
        }
    }
}

fn normalize_app_name(raw: &str) -> String {
    let mut out = String::new();
    for c in raw.chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c.to_ascii_lowercase());
        } else if matches!(c, '-' | '_' | ' ' | '.') && !out.ends_with('_') && !out.is_empty() {
            out.push('_');
        }
    }
    let trimmed = out.trim_end_matches('_');
    if trimmed.is_empty() {
        return String::new();
    }
    if trimmed.starts_with(|c: char| c.is_ascii_digit()) { format!("app_{trimmed}") } else { trimmed.to_string() }
}

fn init(a: &Args) -> i32 {
    let Some(raw_name) = a.rest.first() else {
        eprintln!("usage: kumi init <name|.> [--site | --with <component>,<component>]");
        return 2;
    };
    let (dir, name) = if raw_name == "." {
        let cwd = match a.dir.clone() {
            Some(d) => d,
            None => match std::env::current_dir() {
                Ok(d) => d,
                Err(e) => {
                    eprintln!("kumi: cannot read current directory: {e}");
                    return 1;
                }
            },
        };
        let base = cwd.file_name().and_then(|s| s.to_str()).unwrap_or("app").to_string();
        (cwd, normalize_app_name(&base))
    } else {
        let dir = a.dir.clone().unwrap_or_else(|| PathBuf::from(raw_name));
        (dir, normalize_app_name(raw_name))
    };
    let name = name.as_str();
    if !spec::is_ident(name) {
        eprintln!("kumi: the app name `{name}` must be lower-case letters, digits and underscores");
        return 2;
    }
    if dir.join("kumi.toml").exists() {
        eprintln!("kumi: {} already holds an app", dir.display());
        return 1;
    }
    if a.site && a.with.is_some() {
        eprintln!("kumi: --site and --with cannot be combined");
        return 2;
    }
    if a.site {
        return init_site(name, &dir);
    }
    if let Some(list) = &a.with {
        return init_with(name, &dir, list);
    }
    let write = |p: PathBuf, s: &str| std::fs::write(&p, s).map_err(|e| format!("{}: {e}", p.display()));
    let r = std::fs::create_dir_all(dir.join("scripts"))
        .map_err(|e| e.to_string())
        .and_then(|_| write(dir.join("kumi.toml"), &format!("name = \"{name}\"\nformat = {}\nkumi = \">={}\"\nschema = \"schema.sql\"\n# database = \"postgres\" # the default is \"sqlite\"; `kumi docs` has \"Writing for PostgreSQL\"\n# seed = \"seed.sql\"      # rows for `kumi serve` and for property tests\n# login = \"/login\"       # where a signed-out browser is sent\n\n# [fixtures]             # seed SQL by name, for examples that say fixtures = [\"ada\"]\n# ada = \"INSERT INTO users (id, email) VALUES (1, 'ada@example.com')\"\n\n# [[invariant]]\n# name = \"what must always be true\"\n# sql = \"SELECT COUNT(*) FROM ... WHERE ...\"\n# is = 0\n", upgrade::FORMAT, env!("CARGO_PKG_VERSION"))))
        .and_then(|_| write(dir.join("schema.sql"), "-- CREATE TABLE statements. Every query in every script is checked against this file.\n"))
        .and_then(|_| write(dir.join(".gitignore"), ".kumi/\n*.db\n*.db-wal\n*.db-shm\n*.db-lock\n"))
        .and_then(|_| write_agents_md(&dir));
    match r {
        Ok(()) => {
            println!("created {}/ (kumi.toml, schema.sql, AGENTS.md, .gitignore)", dir.display());
            // The shortest way to a passing test first: a script from the template passes as
            // it is, also against an empty schema. Then what to change, in the order it is done.
            println!(
                "\nnext, to a first passing test:\n  cd {}\n  kumi new notes/add        # a script from a template: scripts/notes/add/spec.toml and body.rs\n  kumi test                 # checks it, then runs its example and its property test\n                              # (the first run on a machine builds SQLite: under a minute, once)",
                dir.display()
            );
            println!(
                "\nthen make it yours:\n  1. put your tables in schema.sql\n  2. edit spec.toml: route, input, output, queries, examples\n  3. kumi show notes/add    # what body.rs can use\n  4. write body.rs, and run kumi test again\n\nkumi docs prints the whole contract. kumi serve runs the app on http://127.0.0.1:8080."
            );
            0
        }
        Err(e) => {
            eprintln!("kumi: {e}");
            1
        }
    }
}

/// The `AGENTS.md` a new app starts with: how to work in it, room for what the app's own
/// people add, and the short guide. Agent tools read this file on every request; without it
/// an agent that has never seen Kumi starts by guessing. One that is there already is kept.
fn write_agents_md(dir: &Path) -> Result<(), String> {
    let p = dir.join("AGENTS.md");
    if p.exists() {
        println!("kept {} (add Kumi's guide to it: kumi docs short >> AGENTS.md)", p.display());
        return Ok(());
    }
    std::fs::write(&p, format!("{}\n{}", include_str!("../templates/AGENTS.md"), mcp::SHORT_GUIDE)).map_err(|e| format!("{}: {e}", p.display()))
}

/// `kumi init <name> --site`: a ready-to-run marketing-site starter with layout, CSS, landing
/// page, signup form (`form_anchor`, `form_general_error`, rate limit) and cached thanks page.
fn init_site(name: &str, dir: &Path) -> i32 {
    let write = |rel: &str, text: &str| {
        let p = dir.join(rel);
        p.parent().map_or(Ok(()), std::fs::create_dir_all).and_then(|()| std::fs::write(&p, text)).map_err(|e| format!("{}: {e}", p.display()))
    };
    let kumi_toml = format!(
        "name = \"{name}\"\nformat = {}\nkumi = \">={}\"\nschema = \"schema.sql\"\ndefault_layout = \"site\"\n\n[ui]\ntailwind = true\n",
        upgrade::FORMAT,
        env!("CARGO_PKG_VERSION")
    );
    let schema_sql =
        "CREATE TABLE signups (\n    id INTEGER PRIMARY KEY AUTOINCREMENT,\n    email TEXT NOT NULL UNIQUE,\n    created_ms INTEGER NOT NULL\n);\n";
    let layout_html = format!(
        "<!doctype html>\n<html lang=\"en\">\n<head>\n  <meta charset=\"utf-8\">\n  <meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n  <title>{{{{ title }}}} — {name}</title>\n  <link rel=\"stylesheet\" href=\"/static/styles.css\">\n</head>\n<body class=\"bg-white text-slate-900\">\n  <header class=\"max-w-3xl mx-auto px-6 py-6 flex items-center justify-between\">\n    <a href=\"/\" class=\"font-semibold\">{name}</a>\n    <a href=\"/#signup\" class=\"text-sm\">Get updates</a>\n  </header>\n  <main class=\"max-w-3xl mx-auto px-6 py-8\">{{{{ content }}}}</main>\n</body>\n</html>\n"
    );
    let styles_css = ":root { --accent: #4f46e5; }\n.btn { display: inline-flex; align-items: center; padding: 0.6rem 1.1rem; border-radius: 0.5rem; background: var(--accent); color: #fff; font-weight: 600; }\n.field { width: 100%; padding: 0.55rem 0.75rem; border: 1px solid #cbd5e1; border-radius: 0.5rem; }\n.err { color: #b91c1c; font-size: 0.875rem; }\n";
    let home_spec = "kind = \"page\"\nroute = \"GET /\"\nactor = \"public\"\ntitle = \"Home\"\ncache = { until = \"midnight\" }\n\n[output]\nnow = \"int\"\n\n[[example]]\nname = \"renders landing page\"\nnow = 1796860800000\nok = {}\nhtml_contains = [\"id=\\\"signup\\\"\", \"2026\"]\n";
    let home_body = "pub fn run(cx: &mut Cx, _input: Input) -> Result<Output, Error> {\n    Ok(Output { now: cx.now })\n}\n";
    let home_view = "<section class=\"py-8\">\n  <h1 class=\"text-3xl font-bold mb-3\">Welcome</h1>\n  <p class=\"text-slate-600 mb-8\">Edit <code>scripts/site/home/view.html</code> and <code>static/styles.css</code> while running <code>kumi serve --watch</code>.</p>\n</section>\n<section id=\"signup\" class=\"p-6 rounded-xl ring-1 ring-slate-200 shadow-sm\">\n  <h2 class=\"text-xl font-semibold mb-3\">Stay in the loop</h2>\n  {% if form_general_error %}<p class=\"err mb-3\">{{ form_general_error }}</p>{% end %}\n  <form method=\"post\" action=\"/signup\" class=\"flex flex-col gap-3\">\n    <label class=\"text-sm font-medium\" for=\"email\">Email</label>\n    <input id=\"email\" name=\"email\" type=\"email\" class=\"field\" value=\"{{ form.email }}\" required>\n    {% if invalid.email %}<p class=\"err\">{{ invalid.email }}</p>{% end %}\n    <div><button type=\"submit\" class=\"btn\">Sign up</button></div>\n  </form>\n</section>\n<footer class=\"mt-12 text-xs text-slate-500\">&copy; {{ now | year }}</footer>\n";
    let signup_spec = "kind = \"action\"\nroute = \"POST /signup\"\nactor = \"public\"\nform = \"site/home\"\nform_anchor = \"signup\"\nredirect = \"/thanks\"\nlimit = \"10/minute per address\"\n\n[input]\nemail = { type = \"text\", min = 5, max = 200, trim = true }\n\n[output]\nid = \"int\"\n\n[errors]\nalready_signed_up = { status = 409, message = \"That email is already on the list.\" }\n\n[effects]\nread = [\"signups\"]\nwrite = [\"signups\"]\n\n[query.existing]\nsql = \"SELECT id FROM signups WHERE email = :email\"\nargs = { email = \"text\" }\nreturns = \"one?\"\n\n[query.insert]\nsql = \"INSERT INTO signups (email, created_ms) VALUES (:email, :created_ms)\"\nargs = { email = \"text\", created_ms = \"int\" }\nreturns = \"id\"\n\n[[example]]\nname = \"signs up a new visitor\"\ninput = { email = \"ada@example.com\" }\nok = {}\n\n[[example]]\nname = \"rejects duplicate email\"\nseed = \"INSERT INTO signups (email, created_ms) VALUES ('ada@example.com', 1);\"\ninput = { email = \"ada@example.com\" }\nerr = \"already_signed_up\"\nhtml_contains = [\"already on the list\", \"kumi-anchor\"]\n";
    let signup_body = "pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {\n    let email = input.email.to_ascii_lowercase();\n    if !email.contains('@') || !email.contains('.') {\n        return Err(Error::Invalid(\"email: Please enter a valid email address.\".into()));\n    }\n    if cx.db.existing(&email)?.is_some() {\n        return Err(Error::AlreadySignedUp);\n    }\n    let id = cx.db.insert(&email, cx.now)?;\n    Ok(Output { id })\n}\n";
    let thanks_spec = "kind = \"page\"\nroute = \"GET /thanks\"\nactor = \"public\"\ntitle = \"Thanks\"\ncache = true\n\n[[example]]\nname = \"renders thanks page\"\nok = {}\nhtml_contains = [\"Thanks for signing up\"]\n";
    let thanks_body = "pub fn run(_cx: &mut Cx, _input: Input) -> Result<Output, Error> {\n    Ok(Output {})\n}\n";
    let thanks_view = "<section class=\"py-12\">\n  <h1 class=\"text-3xl font-bold mb-3\">Thanks for signing up</h1>\n  <p class=\"text-slate-600 mb-6\">We will be in touch soon.</p>\n  <a href=\"/\" class=\"btn\">Back home</a>\n</section>\n";
    let res = write("kumi.toml", &kumi_toml)
        .and_then(|()| write("schema.sql", schema_sql))
        .and_then(|()| write(".gitignore", ".kumi/\n*.db\n*.db-wal\n*.db-shm\n*.db-lock\n"))
        .and_then(|()| write_agents_md(dir))
        .and_then(|()| write("layouts/site.html", &layout_html))
        .and_then(|()| write("static/styles.css", styles_css))
        .and_then(|()| write("scripts/site/home/spec.toml", home_spec))
        .and_then(|()| write("scripts/site/home/body.rs", home_body))
        .and_then(|()| write("scripts/site/home/view.html", home_view))
        .and_then(|()| write("scripts/site/signup/spec.toml", signup_spec))
        .and_then(|()| write("scripts/site/signup/body.rs", signup_body))
        .and_then(|()| write("scripts/site/thanks/spec.toml", thanks_spec))
        .and_then(|()| write("scripts/site/thanks/body.rs", thanks_body))
        .and_then(|()| write("scripts/site/thanks/view.html", thanks_view));
    match res {
        Ok(()) => {
            println!("created {}/ (marketing-site starter: layout, CSS, landing page, signup form, thanks page)", dir.display());
            println!("\nnext:\n  cd {}\n  kumi test\n  kumi serve --port 8080 --watch", dir.display());
            0
        }
        Err(e) => {
            eprintln!("kumi: {e}");
            1
        }
    }
}

/// `kumi init <name> --with accounts,teams`: an app that starts with components. It gets
/// what they need of an app (a layout called `main`, a seed file, a home page, so that there
/// is a script before the first of them is added), and then each component is added as
/// `kumi add` adds it: shown, checked and tested with the app, and only then written.
fn init_with(name: &str, dir: &Path, list: &str) -> i32 {
    let mut wanted: Vec<&str> = list.split(',').map(str::trim).filter(|n| !n.is_empty()).collect();
    wanted.dedup();
    // Each must be one this kumi carries, and one that needs nothing it can only be told
    // once the app has tables of its own. Said before anything is written.
    let known = component::first_party_names();
    for n in &wanted {
        if !known.iter().any(|(k, _)| k == n) {
            eprintln!(
                "kumi: `{n}` is not a component this kumi carries\n  fix: `kumi components` lists them: {}",
                known.iter().map(|(k, _)| k.as_str()).collect::<Vec<_>>().join(", ")
            );
            return 2;
        }
        if let Some((_, parameters)) = known.iter().find(|(k, p)| k == n && !p.is_empty()) {
            eprintln!(
                "kumi: `{n}` is made for a table of the app and must be told which ({}), and a new app has none yet\n  fix: leave it out of --with; once the table is in schema.sql: kumi add {n} {}",
                parameters.join(", "),
                parameters.iter().map(|p| format!("--set {p}=<...>")).collect::<Vec<_>>().join(" ")
            );
            return 2;
        }
    }
    if wanted.is_empty() {
        eprintln!(
            "kumi: --with names no component\n  fix: kumi init {name} --with accounts,teams (`kumi components` lists them), or leave --with out for an empty app"
        );
        return 2;
    }
    // `accounts` brings the users table that others expect, so it goes first.
    wanted.sort_by_key(|n| *n != "accounts");
    let accounts = wanted.contains(&"accounts");
    let manifests: Vec<component::Manifest> = wanted.iter().filter_map(|n| component::first_party_manifest(n)).collect();
    let write = |file: &str, text: &str| {
        let p = dir.join(file);
        p.parent().map_or(Ok(()), std::fs::create_dir_all).and_then(|()| std::fs::write(&p, text)).map_err(|e| format!("{}: {e}", p.display()))
    };
    // The layout leads to every page the components bring, each shown to whom it is for: a
    // sign-in page to someone who is not signed in, the rest (and a form that signs out) to
    // someone who is, so that no component has to tell the adopter to link to it. The pages
    // of one role are on the home page, for that role (a layout cannot ask for a role, a
    // page's body can).
    let anchor = |l: &component::Link| match l.form {
        true => format!("<form method=\"post\" action=\"{}\"><button>{}</button></form>", l.href, l.label),
        false => format!("<a href=\"{}\">{}</a>", l.href, l.label),
    };
    let shown_to = |signed_out: bool| -> Vec<String> {
        // Links first, then the forms.
        let of =
            |form: bool| manifests.iter().flat_map(|m| &m.links).filter(move |l| l.role.is_none() && l.signed_out == signed_out && l.form == form).map(anchor);
        of(false).chain(of(true)).collect()
    };
    let for_admins: Vec<String> = manifests.iter().flat_map(|m| &m.links).filter(|l| l.role.as_deref() == Some("admin")).map(anchor).collect();
    // Without `accounts` nobody signs in through a page of these components: one list.
    let nav = match accounts {
        true => format!("{{% if actor %}}{}{{% else %}}{}{{% end %}}", shown_to(false).join(" "), shown_to(true).join(" ")),
        false => shown_to(false).into_iter().chain(shown_to(true)).collect::<Vec<_>>().join(" "),
    };
    let admin_part = match for_admins.is_empty() {
        true => String::new(),
        false => format!("{{% if admin %}}<h2>For admins</h2>\n<p>{}</p>{{% end %}}\n", for_admins.join(" ")),
    };
    let made = write(
        "kumi.toml",
        &format!(
            "name = \"{name}\"\nformat = {}\nkumi = \">={}\"\nschema = \"schema.sql\"\nseed = \"seed.sql\"\n# database = \"postgres\" # the default is \"sqlite\"; `kumi docs` has \"Writing for PostgreSQL\"\n",
            upgrade::FORMAT,
            env!("CARGO_PKG_VERSION")
        ),
    )
    .and_then(|()| write("schema.sql", "-- CREATE TABLE statements. Every query in every script is checked against this file.\n"))
    .and_then(|()| write("seed.sql", "-- Rows for `kumi serve` and for property tests.\n"))
    .and_then(|()| write(".gitignore", ".kumi/\n*.db\n*.db-wal\n*.db-shm\n*.db.files/\n"))
    .and_then(|()| write_agents_md(dir))
    .and_then(|()| {
        write(
            "static/kumi.css",
            ":root { color-scheme: light dark; --bg: #ffffff; --fg: #0f172a; --muted: #64748b; --card: #f8fafc; --border: #e2e8f0; --accent: #2563eb; --accent-fg: #ffffff; --danger: #dc2626; }\n@media (prefers-color-scheme: dark) { :root { --bg: #0b1120; --fg: #f1f5f9; --muted: #94a3b8; --card: #111827; --border: #1e293b; --accent: #3b82f6; --danger: #f87171; } }\n*, *::before, *::after { box-sizing: border-box; }\nbody { margin: 0; font-family: system-ui, -apple-system, BlinkMacSystemFont, \"Segoe UI\", Roboto, sans-serif; line-height: 1.55; background: var(--bg); color: var(--fg); }\nheader { display: flex; flex-wrap: wrap; align-items: center; gap: 1rem; max-width: 56rem; margin: 0 auto; padding: 1rem 1.25rem; border-bottom: 1px solid var(--border); }\nheader > a:first-child { font-weight: 700; margin-right: auto; text-decoration: none; color: var(--fg); }\nheader a { color: var(--muted); text-decoration: none; font-size: 0.925rem; }\nheader a:hover { color: var(--fg); }\nheader form { display: inline; margin: 0; }\nmain { max-width: 56rem; margin: 0 auto; padding: 2rem 1.25rem; }\nh1, h2, h3 { line-height: 1.25; letter-spacing: -0.015em; }\nform { display: grid; gap: 0.75rem; max-width: 28rem; }\nlabel { display: grid; gap: 0.3rem; font-size: 0.875rem; font-weight: 500; }\ninput, select, textarea { width: 100%; padding: 0.55rem 0.75rem; border: 1px solid var(--border); border-radius: 0.5rem; background: var(--bg); color: var(--fg); font: inherit; }\ninput:focus, select:focus, textarea:focus { outline: 2px solid var(--accent); outline-offset: 1px; }\nbutton { display: inline-flex; align-items: center; justify-content: center; padding: 0.55rem 1rem; border: 0; border-radius: 0.5rem; background: var(--accent); color: var(--accent-fg); font: inherit; font-weight: 600; cursor: pointer; }\nbutton:hover { opacity: 0.92; }\nheader button { background: transparent; color: var(--muted); padding: 0.25rem 0.5rem; font-weight: 500; }\nheader button:hover { color: var(--fg); }\ntable { width: 100%; border-collapse: collapse; margin: 1rem 0; }\nth, td { text-align: left; padding: 0.6rem 0.75rem; border-bottom: 1px solid var(--border); }\n[role=\"alert\"], .error { color: var(--danger); font-size: 0.875rem; }\n",
        )
    })
    .and_then(|()| {
        write(
            "layouts/main.html",
            &format!(
                "<!doctype html>\n<html lang=\"en\">\n<head>\n<meta charset=\"utf-8\">\n<meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n<title>{{{{ title }}}} · {name}</title>\n<link rel=\"stylesheet\" href=\"/static/kumi.css\">\n</head>\n<body>\n<header><a href=\"/\">{name}</a> {nav}</header>\n<main>\n{{{{ content }}}}\n</main>\n</body>\n</html>\n"
            ),
        )
    })
    .and_then(|()| {
        write(
            "scripts/home/index/spec.toml",
            "kind = \"page\"\nroute = \"GET /\"\nactor = \"public\"\ntitle = \"Home\"\nlayout = \"main\"\ndoc = \"The first page of the app. It knows who is signed in, and shows an admin where the admin pages are.\"\n\n[input]\n\n[output]\nsigned_in = \"bool\"\nadmin = \"bool\"\n\n[effects]\n\n[[example]]\nname = \"greets a visitor\"\nanonymous = true\ninput = {}\nok = { signed_in = false, admin = false }\nhtml_contains = [\"<h1>\"]\nhtml_lacks = [\"For admins\"]\n\n[[example]]\nname = \"knows who is signed in\"\nactor = { id = 7 }\ninput = {}\nok = { signed_in = true, admin = false }\nhtml_lacks = [\"For admins\"]\n\n[[example]]\nname = \"knows an admin\"\nactor = { id = 3, role = \"admin\" }\ninput = {}\nok = { signed_in = true, admin = true }\n",
        )
    })
    .and_then(|()| {
        write(
            "scripts/home/index/body.rs",
            "pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {\n    let _ = input;\n    // The role is the one the session was given at sign-in.\n    let admin = cx.actor.as_ref().is_some_and(|a| a.role == \"admin\");\n    Ok(Output { signed_in: cx.actor.is_some(), admin })\n}\n",
        )
    })
    .and_then(|()| {
        write(
            "scripts/home/index/view.html",
            &format!("<h1>{name}</h1>\n{{% if signed_in %}}<p>You are signed in.</p>{{% else %}}<p>Welcome.</p>{{% end %}}\n{admin_part}"),
        )
    });
    if let Err(e) = made {
        eprintln!("kumi: {e}");
        return 1;
    }
    println!("created {}/ (kumi.toml, schema.sql, seed.sql, AGENTS.md, layouts/main.html, scripts/home/index, .gitignore)", dir.display());
    // The folder by its whole path, as every other command finds an app's root.
    let root = dir.canonicalize().unwrap_or_else(|_| dir.to_path_buf());
    let mut added: Vec<&str> = Vec::new();
    for (n, m) in wanted.iter().zip(&manifests) {
        println!();
        let args = component::AddArgs {
            name: Some(n.to_string()),
            as_name: None,
            set: Vec::new(),
            from: None,
            layout: None,
            dry_run: false,
            json: false,
            quiet_next: true,
        };
        let code = component::add(&root, &args);
        if code != 0 {
            eprintln!(
                "\nkumi init: `{n}` was not added, so the app holds {}. It is a sound app as it is: fix what `{n}` named and run `kumi add {n}` in {}, or go on without it",
                if added.is_empty() { "no component yet".to_string() } else { added.join(", ") },
                dir.display()
            );
            return code;
        }
        added.push(n);
        // What the component needs in kumi.toml goes in now that its tables are there: a
        // key of the app before the first table, a table of its own at the end.
        for (key, lines, _) in &m.kumi_toml {
            let file = root.join("kumi.toml");
            let text = std::fs::read_to_string(&file).unwrap_or_default();
            let lines = lines.trim();
            let with = match (lines.starts_with('['), text.find("\n[")) {
                (false, Some(at)) => format!("{}\n{lines}{}", &text[..at], &text[at..]),
                (false, None) => format!("{}\n{lines}\n", text.trim_end()),
                (true, _) => format!("{}\n\n{lines}\n", text.trim_end()),
            };
            if let Err(e) = std::fs::write(&file, with) {
                eprintln!("kumi: {}: {e}", file.display());
                return 1;
            }
            println!("  kumi.toml: `{key}` added");
        }
    }
    // The lines that went into kumi.toml after the last component was verified are held
    // to the same check as everything else.
    let checked = std::env::current_exe().ok().and_then(|exe| std::process::Command::new(exe).arg("test").arg("--dir").arg(&root).output().ok());
    match &checked {
        Some(out) if out.status.success() => println!("\n{}", String::from_utf8_lossy(&out.stdout).lines().last().unwrap_or_default()),
        Some(out) => {
            eprintln!(
                "\nkumi init: the app was made, and does not pass with what was added to kumi.toml:\n{}{}",
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            );
            return 1;
        }
        None => {}
    }
    // What is left to do, said once: the same step of several components is one step.
    let all: Vec<(&str, component::Steps)> = added.iter().filter_map(|n| component::steps_in_app(&root, n).map(|(_, s)| (*n, s))).collect();
    let mut steps: Vec<String> = Vec::new();
    for (n, s) in &all {
        steps.extend(s.secrets.iter().map(|(k, what)| format!("set {k} in the server's environment ({n}): {what}")));
        steps.extend(s.kumi_toml.iter().map(|(key, _, why)| format!("add `{key}` to kumi.toml, {why} ({n}: its README has the lines)")));
    }
    let site: Vec<String> = all.iter().flat_map(|(_, s)| s.site.iter().cloned()).collect();
    steps.extend(component::site_step(&site));
    let links: Vec<component::Link> = all.iter().flat_map(|(_, s)| s.links.iter().cloned()).collect();
    steps.extend(component::links_step(&links));
    for (n, s) in &all {
        steps.extend(s.own.iter().map(|step| format!("{n}: {step}")));
    }
    steps.push(format!("read components/<name>/README.md of each ({}): what it does, and what is safe to change. Their files are yours now", added.join(", ")));
    println!("\nkumi init: ok · `{name}` starts with {}\n\nwhat is left to do:", added.join(", "));
    for (i, step) in steps.iter().enumerate() {
        println!("  {}. {step}", i + 1);
    }
    println!(
        "\nnext:\n  cd {}\n  kumi serve                # the app on http://127.0.0.1:8080\n  kumi test                 # its whole suite, the components' examples included\n  kumi new notes/add        # a script of your own, from a template",
        dir.display()
    );
    0
}

fn new_script(a: &Args) -> i32 {
    let root = match find_root(a.dir.clone()) {
        Ok(r) => r,
        Err(e) => {
            eprintln!("kumi: {e}");
            return 2;
        }
    };
    let Some((shard, name)) = a.rest.first().and_then(|s| s.split_once('/')) else {
        eprintln!("usage: kumi new <shard>/<name> [--kind action|page|job]");
        return 2;
    };
    if !spec::is_ident(shard) || !spec::is_ident(name) {
        eprintln!("kumi: shard and name must be lower-case words with underscores");
        return 2;
    }
    let dir = root.join("scripts").join(shard).join(name);
    if dir.exists() {
        eprintln!("kumi: {} already exists", dir.display());
        return 1;
    }
    // A page of an app that has the layout `main` starts inside it, as the app's other pages are.
    let layout = if root.join("layouts").join("main.html").is_file() { "layout = \"main\"\n" } else { "" };
    let (spec_text, view) = match a.kind.as_str() {
        "action" => (
            format!(
                "kind = \"action\"\nroute = \"POST /{shard}/{name}\"\nactor = \"user\"\ndoc = \"What this does, in one sentence.\"\n\n[input]\n# id = \"int\"\n# note = {{ type = \"text\", max = 200, optional = true }}\n\n[output]\n# id = \"int\"\n\n[errors]\n# not_found = 404\n\n[effects]\n# read = [\"table\"]\n# write = [\"table\"]\n\n# [query.find]\n# sql = \"SELECT id FROM table WHERE id = :id\"\n# args = {{ id = \"int\" }}\n# returns = \"one?\"\n\n[[example]]\nname = \"works\"\ninput = {{}}\nok = {{}}\n"
            ),
            None,
        ),
        "page" => (
            format!(
                "kind = \"page\"\nroute = \"GET /{shard}/{name}\"\nactor = \"user\"\ntitle = \"{name}\"\n{layout}doc = \"What this page shows, in one sentence.\"\n\n[input]\n\n[output]\n# rows = \"rows:list\"\n\n[effects]\n# read = [\"table\"]\n\n# [query.list]\n# sql = \"SELECT id FROM table ORDER BY id DESC LIMIT 50\"\n# returns = \"many\"\n# allow_scan = true\n\n[[example]]\nname = \"renders\"\ninput = {{}}\nok = {{}}\n"
            ),
            Some("<h1>Title</h1>\n"),
        ),
        "job" => (
            "kind = \"job\"\ndoc = \"What this job does, in one sentence.\"\n\n[input]\n# id = \"int\"\n\n[output]\n\n[effects]\n\n[[example]]\nname = \"works\"\ninput = {}\nok = {}\n".to_string(),
            None,
        ),
        other => {
            eprintln!("kumi: unknown kind `{other}`; use action, page or job");
            return 2;
        }
    };
    let write = |p: PathBuf, s: &str| std::fs::write(&p, s).map_err(|e| format!("{}: {e}", p.display()));
    let r = std::fs::create_dir_all(&dir)
        .map_err(|e| e.to_string())
        .and_then(|_| write(dir.join("spec.toml"), &spec_text))
        .and_then(|_| {
            write(dir.join("body.rs"), "pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {\n    let _ = (cx, input);\n    Ok(Output {})\n}\n")
        })
        .and_then(|_| match view {
            Some(v) => write(dir.join("view.html"), v),
            None => Ok(()),
        });
    match r {
        Ok(()) => {
            println!("created scripts/{shard}/{name}/ (spec.toml, body.rs{})", if view.is_some() { ", view.html" } else { "" });
            println!("next: fill in spec.toml, run `kumi show {shard}/{name}`, write body.rs, run `kumi test`");
            0
        }
        Err(e) => {
            eprintln!("kumi: {e}");
            1
        }
    }
}

/// `kumi password <text>`: the hash to put in a seed file or an example's seed.
fn password(a: &Args) -> i32 {
    use kumi_rt::password::{TEST_LN, cost_setting, hash_with};
    let [text] = a.rest.as_slice() else {
        eprintln!(
            "usage: kumi password <text> [--release]\n  prints the hash of <text> as cx.password.hash stores it; put it in a seed file or an example's seed"
        );
        return 2;
    };
    let hash = if a.release {
        // A real password: today's cost and a salt nobody has seen.
        let ln = match cost_setting() {
            Ok(ln) => ln,
            Err(e) => {
                eprintln!("kumi: {e}");
                return 2;
            }
        };
        let (a, b) = (kumi_rt::run::fresh_seed(), kumi_rt::run::fresh_seed());
        let mut salt = [0u8; 16];
        salt[..8].copy_from_slice(&a.to_le_bytes());
        salt[8..].copy_from_slice(&b.to_le_bytes());
        hash_with(text, &salt, ln)
    } else {
        // Demo data: the same text gives the same line, so a seed file does not change
        // every time it is made again.
        let salt = kumi_rt::sha::sha256(format!("kumi seed salt {text}").as_bytes());
        hash_with(text, &salt[..16], TEST_LN)
    };
    println!("{hash}");
    0
}

/// `kumi seal <text>`: encrypt a value as `enc:v1:...` for a seed file, fixture, or example.
fn seal(a: &Args) -> i32 {
    let [text] = a.rest.as_slice() else {
        eprintln!(
            "usage: kumi seal <text> [--key-env <NAME>] [--release]\n  prints <text> sealed as `enc:v1:...` for a seed file or example (uses the deterministic dev/test key unless --key-env or --release is passed)"
        );
        return 2;
    };
    let out = if let Some(env_name) = &a.key_env {
        let Ok(raw) = std::env::var(env_name) else {
            eprintln!("kumi: environment variable `{env_name}` is not set");
            return 2;
        };
        if raw.len() < 16 {
            eprintln!("kumi: `{env_name}` must be at least 16 characters long");
            return 2;
        }
        if a.release { kumi_rt::crypto::seal_random(text, raw.as_bytes()) } else { kumi_rt::crypto::seal_deterministic(text, Some(raw.as_bytes())) }
    } else if a.release {
        let Some(raw) = kumi_rt::run::env_kumi("KUMI_ENCRYPTION_KEY") else {
            eprintln!("kumi: --release requires KUMI_ENCRYPTION_KEY (or pass --key-env <NAME>)");
            return 2;
        };
        if raw.len() < 16 {
            eprintln!("kumi: KUMI_ENCRYPTION_KEY must be at least 16 characters long");
            return 2;
        }
        kumi_rt::crypto::seal_random(text, raw.as_bytes())
    } else {
        // Deterministic dev/test sealing: identical text produces the same token so seed files stay clean in git.
        kumi_rt::crypto::seal_deterministic(text, None)
    };
    println!("{out}");
    0
}

/// `kumi secrets [--json]`: list every secret env var declared across the app, whether it is
/// required or optional, and whether it is currently set (never prints values).
fn secrets_cmd(a: &Args) -> i32 {
    let root = match find_root(a.dir.clone()) {
        Ok(r) => r,
        Err(e) => {
            eprintln!("kumi: {e}");
            return 2;
        }
    };
    let loaded = match load(&root, a.json) {
        Ok(x) => x,
        Err(code) => return code,
    };
    let app = loaded.app;
    // name -> (required, used_by)
    let mut map: std::collections::BTreeMap<String, (bool, Vec<String>)> = std::collections::BTreeMap::new();
    let mut record = |name: &str, required: bool, who: String| {
        let entry = map.entry(name.to_string()).or_insert_with(|| (false, Vec::new()));
        if required {
            entry.0 = true;
        }
        if !entry.1.contains(&who) {
            entry.1.push(who);
        }
    };
    if app.specs.iter().any(|s| s.session || s.actor != spec::ActorRule::Public) {
        record("KUMI_SECRET", true, "sessions".to_string());
    }
    if app.specs.iter().any(|s| s.files) {
        record("KUMI_SECRET", true, "files".to_string());
    }
    if app.specs.iter().any(|s| s.request_meta) {
        record("KUMI_SECRET", true, "request_meta".to_string());
    }
    if app.specs.iter().any(|s| s.crypto) {
        record("KUMI_ENCRYPTION_KEY", true, "cx.crypto".to_string());
        record("KUMI_ENCRYPTION_KEY_OLD", false, "cx.crypto (rotation)".to_string());
    }
    for s in &app.specs {
        for h in &s.http {
            if let Some(sec) = &h.secret {
                record(sec, !h.optional, format!("{} (http:{})", s.id, h.host));
            }
            for (_, sec) in &h.json_secrets {
                record(sec, !h.optional, format!("{} (http:{})", s.id, h.host));
            }
        }
        if let Some(w) = &s.webhook
            && w.scheme != spec::WebhookScheme::None
            && !w.secret.is_empty()
        {
            record(&w.secret, !w.optional, format!("{} (webhook)", s.id));
        }
        for sec in &s.secrets {
            record(sec, false, format!("{} (effects.secrets)", s.id));
        }
    }
    if a.json {
        for (name, (req, used_by)) in &map {
            let is_set = std::env::var(name).is_ok_and(|v| !v.trim().is_empty());
            let mut line = String::from("{\"name\":");
            kumi_rt::json::str_into(&mut line, name);
            line.push_str(&format!(",\"required\":{req},\"set\":{is_set},\"used_by\":["));
            for (i, u) in used_by.iter().enumerate() {
                if i > 0 {
                    line.push(',');
                }
                kumi_rt::json::str_into(&mut line, u);
            }
            line.push_str("]}");
            println!("{line}");
        }
        return 0;
    }
    if map.is_empty() {
        println!("no secret environment variables declared in this app");
        return 0;
    }
    let wn = map.keys().map(|k| k.len()).max().unwrap_or(4).max(4);
    for (name, (req, used_by)) in &map {
        let is_set = std::env::var(name).is_ok_and(|v| !v.trim().is_empty());
        let kind = if *req { "required" } else { "optional" };
        let state = if is_set { "set  " } else { "unset" };
        println!("{name:<wn$}  {kind:<8}  {state}  {}", used_by.join(", "));
    }
    0
}

/// `kumi jobs [--env <name>] [--db <path|url>] [--json]` or
/// `kumi jobs queue <shard>/<name> ['<json>'] [--env <name>] [--db <path|url>] [--json]`:
/// inspect or enqueue rows in `kumi_jobs`.
fn jobs_cmd(a: &Args) -> i32 {
    use kumi_rt::db::{Conn, Val};
    let root = match find_root(a.dir.clone()) {
        Ok(r) => r,
        Err(e) => {
            eprintln!("kumi: {e}");
            return 2;
        }
    };
    let is_queue = a.rest.first().map(String::as_str) == Some("queue");
    let env = match env::resolve(&root, a.env.as_deref()) {
        Ok(e) => e,
        Err(e) => {
            eprintln!("kumi: {e}");
            return 2;
        }
    };
    let manifest = std::fs::read_to_string(root.join("kumi.toml")).ok().and_then(|t| t.parse::<toml::Table>().ok());
    let db_kind = manifest.as_ref().and_then(|t| t.get("database").and_then(|v| v.as_str()).map(str::to_string)).unwrap_or_else(|| "sqlite".into());
    let app_name = manifest.as_ref().and_then(|t| t.get("name").and_then(|v| v.as_str()).map(str::to_string)).unwrap_or_else(|| "app".into());
    let runtime_schema = manifest
        .as_ref()
        .and_then(|t| t.get("db").and_then(toml::Value::as_table))
        .and_then(|t| t.get("runtime_schema").and_then(|v| v.as_str()).map(str::to_string));

    let explicit_db = a.db.clone().or_else(|| std::env::var("KUMI_DB").ok().filter(|v| !v.is_empty()));
    let is_pg = match explicit_db.as_deref() {
        Some(url) => url.starts_with("postgres://") || url.starts_with("postgresql://"),
        None => db_kind == "postgres",
    };

    let open_db = || -> Result<Option<Box<dyn Conn>>, i32> {
        if let Some(target) = explicit_db.as_deref() {
            if target.starts_with("postgres://") || target.starts_with("postgresql://") {
                let mut cfg = match kumi_rt::postgres::Config::parse(target) {
                    Ok(c) => c,
                    Err(e) => {
                        eprintln!("kumi jobs: {e}");
                        return Err(2);
                    }
                };
                if let Some(rs) = runtime_schema.as_deref() {
                    let existing = cfg.options.take();
                    cfg.options = Some(match existing {
                        Some(o) if o.contains("search_path=") => o,
                        Some(o) if !o.trim().is_empty() => format!("{o} -c search_path=public,{rs}"),
                        _ => format!("-c search_path=public,{rs}"),
                    });
                }
                match kumi_rt::postgres::PgConn::connect(&cfg) {
                    Ok(c) => return Ok(Some(Box::new(c))),
                    Err(e) => {
                        eprintln!("kumi jobs: {}", e.0);
                        return Err(1);
                    }
                }
            }
            let p = std::path::Path::new(target);
            if !p.is_file() {
                if is_queue {
                    eprintln!("kumi jobs queue: database file `{target}` does not exist");
                    return Err(1);
                }
                return Ok(None);
            }
            return match kumi_rt::sqlite::Sqlite::open(target) {
                Ok(c) => Ok(Some(Box::new(c))),
                Err(e) => {
                    eprintln!("kumi jobs: {}", e.0);
                    Err(1)
                }
            };
        }
        if db_kind == "postgres" {
            let schema = pg::env_schema(&app_name, &root, env.slug.as_deref());
            let mut c = match pg::connect() {
                Ok(c) => c,
                Err(p) => {
                    eprintln!("kumi jobs: {}\n  fix: {}", p.msg, p.fix);
                    return Err(1);
                }
            };
            let exists = c
                .query("SELECT 1 FROM information_schema.tables WHERE table_schema = ?1 AND table_name = 'kumi_jobs'", &[Val::from(schema.as_str())])
                .ok()
                .is_some_and(|r| !r.is_empty());
            if !exists {
                return Ok(None);
            }
            if let Err(e) = c.batch(&format!("SET search_path TO \"{}\"", schema.replace('"', "\"\""))) {
                eprintln!("kumi jobs: {}", e.0);
                return Err(1);
            }
            Ok(Some(Box::new(c)))
        } else {
            let path = env.sqlite();
            if !path.is_file() {
                return Ok(None);
            }
            match kumi_rt::sqlite::Sqlite::open(&path.to_string_lossy()) {
                Ok(c) => Ok(Some(Box::new(c))),
                Err(e) => {
                    eprintln!("kumi jobs: {}", e.0);
                    Err(1)
                }
            }
        }
    };

    if is_queue {
        let Some(script_id) = a.rest.get(1) else {
            eprintln!("usage: kumi jobs queue <shard>/<name> ['<json>'] [--env <name>] [--db <path|url>] [--json]");
            return 2;
        };
        let raw_payload = a.rest.get(2).map(String::as_str).unwrap_or("{}");
        let parsed = match kumi_rt::json::parse(raw_payload) {
            Ok(kumi_rt::json::Json::Obj(fields)) => fields,
            Ok(_) => {
                eprintln!("kumi jobs queue: payload must be a JSON object (for example '{{}}')");
                return 2;
            }
            Err(e) => {
                eprintln!("kumi jobs queue: payload is not valid JSON: {e}");
                return 2;
            }
        };
        let loaded = match load(&root, a.json) {
            Ok(x) => x,
            Err(code) => return code,
        };
        let (app, _) = match loaded.whole_app(a.json) {
            Ok(x) => x,
            Err(code) => return code,
        };
        let Some(job_spec) = app.specs.iter().find(|s| s.id == *script_id && s.kind == spec::Kind::Job) else {
            let jobs: Vec<&str> = app.specs.iter().filter(|s| s.kind == spec::Kind::Job).map(|s| s.id.as_str()).collect();
            eprintln!("kumi jobs queue: unknown job `{script_id}`\n  jobs: {}", if jobs.is_empty() { "(none)".to_string() } else { jobs.join(", ") });
            return 2;
        };
        for (k, _) in &parsed {
            if !job_spec.input.iter().any(|f| f.wire_name() == k.as_str() || f.name == *k) {
                let known: Vec<&str> = job_spec.input.iter().map(spec::Field::wire_name).collect();
                eprintln!(
                    "kumi jobs queue: `{script_id}` has no input field `{k}`\n  inputs: {}",
                    if known.is_empty() { "(none)".to_string() } else { known.join(", ") }
                );
                return 2;
            }
        }
        let mut conn = match open_db() {
            Ok(Some(c)) => c,
            Ok(None) => {
                eprintln!("kumi jobs queue: environment `{}` has no database yet (run `kumi serve` first, or pass `--db`)", env.name);
                return 1;
            }
            Err(code) => return code,
        };
        let now_ms = kumi_rt::run::now_ms();
        let sql = if is_pg {
            "INSERT INTO kumi_jobs (script, payload, run_at_ms, attempts) VALUES (?1, ?2, ?3, 0) RETURNING id"
        } else {
            "INSERT INTO kumi_jobs (script, payload, run_at_ms, attempts) VALUES (?1, ?2, ?3, 0)"
        };
        let id = match conn.insert(sql, &[Val::from(script_id.as_str()), Val::from(raw_payload), Val::Int(now_ms)]) {
            Ok(id) => id,
            Err(e) => {
                eprintln!("kumi jobs queue: {}", e.0);
                return 1;
            }
        };
        if a.json {
            let mut out = format!("{{\"id\":{id},\"script\":");
            kumi_rt::json::str_into(&mut out, script_id);
            out.push_str(&format!(",\"run_at_ms\":{now_ms},\"payload\":{raw_payload}}}"));
            println!("{out}");
        } else {
            println!("kumi jobs queue: queued #{id} {script_id}");
        }
        return 0;
    }

    let mut conn = match open_db() {
        Ok(Some(c)) => c,
        Ok(None) => {
            if a.json {
                println!("{{\"env\":{:?},\"pending\":0,\"claimed\":0,\"failed\":0,\"done\":0,\"jobs\":[]}}", env.name);
            } else {
                println!("kumi jobs: environment `{}` has no database yet (run `kumi serve` first)", env.name);
            }
            return 0;
        }
        Err(code) => return code,
    };

    let int_at = |r: &[Val], i: usize| match r.get(i) {
        Some(Val::Int(n)) => *n,
        _ => 0,
    };
    let opt_int = |r: &[Val], i: usize| match r.get(i) {
        Some(Val::Int(n)) => Some(*n),
        _ => None,
    };
    let str_at = |r: &[Val], i: usize| match r.get(i) {
        Some(Val::Text(s)) => s.clone(),
        _ => String::new(),
    };
    let opt_str = |r: &[Val], i: usize| match r.get(i) {
        Some(Val::Text(s)) => Some(s.clone()),
        _ => None,
    };

    let counts = match conn.query(
        "SELECT \
         COALESCE(SUM(CASE WHEN done_ms IS NULL AND claimed_by IS NULL AND error IS NULL THEN 1 ELSE 0 END), 0), \
         COALESCE(SUM(CASE WHEN done_ms IS NULL AND claimed_by IS NOT NULL THEN 1 ELSE 0 END), 0), \
         COALESCE(SUM(CASE WHEN done_ms IS NULL AND claimed_by IS NULL AND error IS NOT NULL THEN 1 ELSE 0 END), 0), \
         COALESCE(SUM(CASE WHEN done_ms IS NOT NULL THEN 1 ELSE 0 END), 0) \
         FROM kumi_jobs",
        &[],
    ) {
        Ok(rows) => rows.first().map(|r| (int_at(r, 0), int_at(r, 1), int_at(r, 2), int_at(r, 3))).unwrap_or((0, 0, 0, 0)),
        Err(e) => {
            eprintln!("kumi jobs: {}", e.0);
            return 1;
        }
    };
    let rows = match conn
        .query("SELECT id, script, run_at_ms, attempts, done_ms, claimed_by, error, output, duration_ms FROM kumi_jobs ORDER BY id DESC LIMIT 50", &[])
    {
        Ok(r) => r,
        Err(e) => {
            eprintln!("kumi jobs: {}", e.0);
            return 1;
        }
    };
    if a.json {
        let mut out = String::from("{\"env\":");
        kumi_rt::json::str_into(&mut out, &env.name);
        out.push_str(&format!(",\"pending\":{},\"claimed\":{},\"failed\":{},\"done\":{},\"jobs\":[", counts.0, counts.1, counts.2, counts.3));
        for (i, r) in rows.iter().enumerate() {
            if i > 0 {
                out.push(',');
            }
            let id = int_at(r, 0);
            let script = str_at(r, 1);
            let run_at_ms = int_at(r, 2);
            let attempts = int_at(r, 3);
            let done_ms = opt_int(r, 4);
            let claimed_by = opt_str(r, 5);
            let error = opt_str(r, 6);
            let output = opt_str(r, 7);
            let duration_ms = opt_int(r, 8);
            let state = if done_ms.is_some() {
                "done"
            } else if claimed_by.is_some() {
                "claimed"
            } else if error.is_some() {
                "failed"
            } else {
                "pending"
            };
            out.push_str(&format!("{{\"id\":{id},\"script\":"));
            kumi_rt::json::str_into(&mut out, &script);
            out.push_str(&format!(",\"state\":\"{state}\",\"attempts\":{attempts},\"run_at_ms\":{run_at_ms},\"duration_ms\":"));
            match duration_ms {
                Some(ms) => out.push_str(&ms.to_string()),
                None => out.push_str("null"),
            }
            out.push_str(",\"error\":");
            match error {
                Some(e) => kumi_rt::json::str_into(&mut out, &e),
                None => out.push_str("null"),
            }
            out.push_str(",\"output\":");
            match output.as_deref() {
                Some(o) if o.starts_with('{') || o.starts_with('[') => out.push_str(o),
                Some(o) => kumi_rt::json::str_into(&mut out, o),
                None => out.push_str("null"),
            }
            out.push('}');
        }
        out.push_str("]}");
        println!("{out}");
        return 0;
    }
    println!("kumi jobs (env `{}`): {} pending · {} claimed · {} failed · {} done", env.name, counts.0, counts.1, counts.2, counts.3);
    for r in &rows {
        let id = int_at(r, 0);
        let script = str_at(r, 1);
        let attempts = int_at(r, 3);
        let done_ms = opt_int(r, 4);
        let claimed_by = opt_str(r, 5);
        let error = opt_str(r, 6);
        let duration_ms = opt_int(r, 8);
        let state = if done_ms.is_some() {
            "done"
        } else if claimed_by.is_some() {
            "claimed"
        } else if error.is_some() {
            "failed"
        } else {
            "pending"
        };
        let dur = duration_ms.map(|ms| format!(", {ms} ms")).unwrap_or_default();
        match error {
            Some(e) => println!("  #{id:<5} {state:<8} {script} (attempts: {attempts}{dur}) — {e}"),
            None => println!("  #{id:<5} {state:<8} {script} (attempts: {attempts}{dur})"),
        }
    }
    0
}

/// `kumi render <shard>/<page> [--actor id:role] [--input '{...}']`: render one page against a
/// seeded in-memory database and print the HTML (or JSON) to stdout.
fn render_cmd(a: &Args) -> i32 {
    let Some(id) = a.rest.first() else {
        eprintln!("usage: kumi render <shard>/<page> [--actor <id>:<role>] [--input '<json>']");
        return 2;
    };
    let root = match find_root(a.dir.clone()) {
        Ok(r) => r,
        Err(e) => {
            eprintln!("kumi: {e}");
            return 2;
        }
    };
    let loaded = match load(&root, a.json) {
        Ok(x) => x,
        Err(code) => return code,
    };
    let mut app = match loaded.whole_app(a.json) {
        Ok((app, _)) => app,
        Err(code) => return code,
    };
    css::prepare(&mut app);
    let Some(s) = app.specs.iter().find(|s| s.id == *id) else {
        let pages: Vec<&str> = app.specs.iter().filter(|s| s.kind == spec::Kind::Page).map(|s| s.id.as_str()).collect();
        eprintln!("kumi: unknown script `{id}`\n  pages: {}", pages.join(", "));
        return 2;
    };
    if s.kind != spec::Kind::Page {
        let kind_name = match s.kind {
            spec::Kind::Action => "action",
            spec::Kind::Page => "page",
            spec::Kind::Job => "job",
        };
        eprintln!("kumi: `{id}` is a {kind_name}, not a page");
        return 2;
    }
    let actor = match &a.actor {
        None => None,
        Some(raw) => match raw.split_once(':') {
            Some((id_str, role)) => match id_str.parse::<i64>() {
                Ok(aid) if !role.is_empty() => Some(kumi_rt::run::Actor::new(aid, role)),
                _ => {
                    eprintln!("kumi: invalid --actor `{raw}` (expected `<id>:<role>`, e.g. `1:admin`)");
                    return 2;
                }
            },
            None => {
                eprintln!("kumi: invalid --actor `{raw}` (expected `<id>:<role>`, e.g. `1:admin`)");
                return 2;
            }
        },
    };
    let input_json = a.input.as_deref().unwrap_or("{}");
    match interp::render_page(&app, s, actor, input_json) {
        Ok(rendered) => {
            println!("{rendered}");
            0
        }
        Err(e) => {
            eprintln!("kumi render: {e}");
            1
        }
    }
}

fn show(a: &Args, routes: bool) -> i32 {
    let root = match find_root(a.dir.clone()) {
        Ok(r) => r,
        Err(e) => {
            eprintln!("kumi: {e}");
            return 2;
        }
    };
    let loaded = match load(&root, a.json) {
        Ok(x) => x,
        Err(code) => return code,
    };
    // What one script's body can use does not depend on a problem in another shard.
    let own_shard_ok = !routes && a.rest.first().and_then(|id| id.split_once('/')).is_some_and(|(shard, _)| !loaded.bad.contains_key(shard));
    let app = match own_shard_ok {
        true => loaded.app,
        false => match loaded.whole_app(a.json) {
            Ok((app, _)) => app,
            Err(code) => return code,
        },
    };
    if routes {
        let wp = app
            .specs
            .iter()
            .map(|s| {
                s.path
                    .iter()
                    .map(|g| {
                        1 + match g {
                            spec::Seg::Lit(l) => l.len(),
                            spec::Seg::Param(p) => p.len() + 1,
                        }
                    })
                    .sum::<usize>()
                    .max(s.schedule.as_ref().map_or(0, |t| t.len()))
            })
            .max()
            .unwrap_or(1)
            .max(1);
        let wi = app.specs.iter().map(|s| s.id.len()).max().unwrap_or(1);
        let who = |s: &spec::Spec| if s.kind == spec::Kind::Job { String::new() } else { s.actor.shown() };
        let wa = app.specs.iter().map(|s| who(s).len()).max().unwrap_or(1);
        let mut ordered: Vec<&spec::Spec> = app.specs.iter().collect();
        ordered.sort_by(|a, b| {
            let a_job = a.kind == spec::Kind::Job;
            let b_job = b.kind == spec::Kind::Job;
            a_job
                .cmp(&b_job)
                .then_with(|| {
                    // Match router precedence: literal segments win over `:param` at the same position.
                    for (sa, sb) in a.path.iter().zip(b.path.iter()) {
                        let ka = matches!(sa, spec::Seg::Param(_));
                        let kb = matches!(sb, spec::Seg::Param(_));
                        let c = ka.cmp(&kb).then_with(|| match (sa, sb) {
                            (spec::Seg::Lit(x), spec::Seg::Lit(y)) => x.cmp(y),
                            (spec::Seg::Param(x), spec::Seg::Param(y)) => x.cmp(y),
                            _ => std::cmp::Ordering::Equal,
                        });
                        if c != std::cmp::Ordering::Equal {
                            return c;
                        }
                    }
                    a.path.len().cmp(&b.path.len())
                })
                .then_with(|| a.method.cmp(&b.method))
                .then_with(|| a.id.cmp(&b.id))
        });
        for s in ordered {
            let path: String = s
                .path
                .iter()
                .map(|g| match g {
                    spec::Seg::Lit(l) => format!("/{l}"),
                    spec::Seg::Param(p) => format!("/:{p}"),
                })
                .collect();
            let actor = who(s);
            match s.kind {
                // A scheduled job shows its schedule where a route shows its path.
                spec::Kind::Job => println!("{:<7}{:<wp$}  {:<wi$}  {:<wa$}  {}", "JOB", s.schedule.as_deref().unwrap_or(""), s.id, actor, s.doc),
                _ => println!("{:<7}{:<wp$}  {:<wi$}  {:<wa$}  {}", s.method, if path.is_empty() { "/".to_string() } else { path }, s.id, actor, s.doc),
            }
        }
        return 0;
    }
    let Some(id) = a.rest.first() else {
        eprintln!("usage: kumi show <shard>/<name>|<shard>|all");
        return 2;
    };
    if id == "all" {
        print!("{}", overview::of(&root, &app, a.full));
        return 0;
    }
    if app.specs.iter().any(|s| s.shard == *id) {
        app.specs.iter().filter(|s| s.shard == *id).for_each(|s| println!("{}", overview::line(s).trim_start()));
        return 0;
    }
    match app.specs.iter().find(|s| &s.id == id) {
        Some(s) => {
            print!("{}", codegen::interface(&app, s));
            0
        }
        None => {
            eprintln!("kumi: no script `{id}`; run `kumi routes` to list them");
            1
        }
    }
}

fn parse_clean_duration(raw: &str) -> Result<std::time::Duration, String> {
    let s = raw.trim();
    if s.len() < 2 {
        return Err(format!("invalid --older-than `{raw}` (use e.g. 30m, 1h, 7d)"));
    }
    let (num, unit) = s.split_at(s.len() - 1);
    let n: u64 = num.parse().map_err(|_| format!("invalid --older-than `{raw}` (use e.g. 30m, 1h, 7d)"))?;
    let mult = match unit {
        "s" => 1,
        "m" => 60,
        "h" => 3600,
        "d" => 86_400,
        _ => return Err(format!("invalid --older-than `{raw}` (unit must be s, m, h, or d)")),
    };
    Ok(std::time::Duration::from_secs(n.saturating_mul(mult)))
}

fn clean_cmd(a: &Args) -> i32 {
    if a.art || a.older_than.is_some() {
        let dur = match a.older_than.as_deref() {
            Some(raw) => match parse_clean_duration(raw) {
                Ok(d) => Some(d),
                Err(e) => {
                    eprintln!("kumi: {e}");
                    return 2;
                }
            },
            None => None,
        };
        match driver::clean_art(dur) {
            Ok(removed) => {
                println!("kumi clean --art: removed {removed} cached artifact{}", if removed == 1 { "" } else { "s" });
                return 0;
            }
            Err(e) => {
                eprintln!("kumi: {e}");
                return 1;
            }
        }
    }
    // Both parts run even when the first fails: a server that cannot be reached must not
    // keep the cache from being emptied.
    let root = find_root(a.dir.clone()).ok();
    match (pg::clean_with(root.as_deref(), a.force), driver::clean(root.as_deref())) {
        (Ok(()), Ok(())) => 0,
        (Err(e), _) | (_, Err(e)) => {
            eprintln!("kumi: {e}");
            1
        }
    }
}

/// `kumi docs guide | head` stops reading when it has enough. The next line kumi prints then
/// ends it, as it ends other commands, without a word about it: `println!` would panic. The
/// exit code is the one a shell gives a command that a closed pipe ended (128 + SIGPIPE).
fn end_quietly_without_a_reader() {
    let before = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let said = info.payload().downcast_ref::<String>().map_or("", String::as_str);
        // 32 is EPIPE; 109 and 232 are what Windows calls a pipe without a reader.
        if said.starts_with("failed printing to std") && ["(os error 32)", "(os error 109)", "(os error 232)"].iter().any(|e| said.ends_with(e)) {
            std::process::exit(141);
        }
        before(info)
    }));
}

fn main() {
    end_quietly_without_a_reader();
    let a = match parse_args(std::env::args().skip(1)) {
        Ok(a) => a,
        Err(code) => std::process::exit(code),
    };
    // `--quick` is a way to run the tests, and to run a recorded call again, in kumi's
    // interpreter. On another command it would be ignored, which a flag must not be:
    // `kumi build --quick` builds exactly as `kumi build` does.
    if a.quick && !matches!(a.cmd.as_str(), "test" | "replay") {
        eprintln!("kumi: --quick goes with `kumi test` and `kumi replay` only\n  fix: `kumi test --quick`; every other command compiles as it always does");
        std::process::exit(2);
    }
    if a.affected && (!matches!(a.cmd.as_str(), "test" | "check") || a.rest.len() > 1) {
        eprintln!(
            "kumi: --affected goes with `kumi test` and `kumi check`, and takes one thing to compare with at most\n  fix: `kumi test --affected`, or `kumi test --affected main`; to test a part of the app you name yourself, leave it out: `kumi test <shard>/<script>`"
        );
        std::process::exit(2);
    }
    let code = match a.cmd.as_str() {
        "check" => compile(&a, Mode::Check),
        "test" if a.quick => quick_union(&a),
        "test" => compile(&a, Mode::Test),
        "verify" => verify::run(&a),
        "engines" => quick::engines(&a),
        "build" => compile(&a, Mode::Build),
        "serve" => serve(&a),
        "replay" => replay(&a),
        "init" => init(&a),
        "new" => new_script(&a),
        "show" => show(&a, false),
        "routes" => show(&a, true),
        "impact" => match find_root(a.dir.clone()) {
            Ok(root) => graph::impact_command(&root, &a.rest, a.json),
            Err(e) => {
                eprintln!("kumi: {e}");
                2
            }
        },
        "graph" => match find_root(a.dir.clone()) {
            Ok(root) => graph::command(&root, a.json),
            Err(e) => {
                eprintln!("kumi: {e}");
                2
            }
        },
        "migrate" => match find_root(a.dir.clone()) {
            Ok(root) => migrate::command(&root, &a.rest),
            Err(e) => {
                eprintln!("kumi: {e}");
                2
            }
        },
        "client" | "mobile" | "desktop" => match find_root(a.dir.clone()) {
            Ok(root) if a.cmd == "client" => client::command(&root, &a.rest, a.out.as_deref(), a.json),
            Ok(root) if a.cmd == "mobile" => mobile::command(&root, &a.rest, a.out.as_deref(), a.json),
            Ok(root) => desktop::command(&root, &a.rest, a.out.as_deref(), a.release, a.json),
            Err(e) => {
                eprintln!("kumi: {e}");
                2
            }
        },
        "upgrade" => match find_root(a.dir.clone()) {
            Ok(root) => upgrade::command(&root, a.check, a.dry_run),
            Err(e) => {
                eprintln!("kumi: {e}");
                2
            }
        },
        "self-update" => {
            let root = find_root(a.dir.clone()).ok();
            self_update::command(&self_update::UpdateArgs {
                root: root.as_deref(),
                check: a.check,
                dry_run: a.dry_run,
                to: a.to.as_deref(),
                from: a.from.as_deref(),
                out: a.out.as_deref(),
                json: a.json,
            })
        }
        "release" => release::command(find_root(a.dir.clone()).ok().as_deref(), &a.rest, a.script.as_deref(), a.to.as_deref(), a.json),
        "env" => match find_root(a.dir.clone()) {
            Ok(root) if a.rest.first().map(|s| s.as_str()) == Some("pull") => {
                cloud::env_pull(&root, &cloud::EnvPullOpts { env: a.env.as_deref().unwrap_or("production"), out: a.out.as_deref(), json: a.json })
            }
            Ok(root) => env::command(&root, &a.rest, a.json),
            Err(e) => {
                eprintln!("kumi: {e}");
                2
            }
        },
        "deploy" => match find_root(a.dir.clone()) {
            Ok(root) => match load(&root, a.json) {
                Ok(loaded) => cloud::deploy(
                    &root,
                    &loaded.app,
                    &cloud::DeployOpts {
                        env: a.env.as_deref().unwrap_or("production"),
                        artifact: a.artifact.as_deref(),
                        summary: a.summary.as_deref(),
                        skip_drift: a.skip_drift,
                        dry_run: a.dry_run,
                        json: a.json,
                    },
                ),
                Err(code) => code,
            },
            Err(e) => {
                eprintln!("kumi: {e}");
                2
            }
        },
        "preview" => match find_root(a.dir.clone()) {
            Ok(root) => {
                cloud::preview(&root, &cloud::PreviewOpts { pr: a.pr, branch: a.branch.as_deref(), ttl: a.ttl, password: a.password.as_deref(), json: a.json })
            }
            Err(e) => {
                eprintln!("kumi: {e}");
                2
            }
        },
        "logs" => match find_root(a.dir.clone()) {
            Ok(root) => cloud::logs(&root, &cloud::LogsOpts { level: a.level.as_deref(), query: a.q.as_deref(), follow: a.follow, json: a.json }),
            Err(e) => {
                eprintln!("kumi: {e}");
                2
            }
        },
        "land" => match find_root(a.dir.clone()) {
            Ok(root) => land::command(&root, &land::LandArgs { target: a.rest.first().cloned(), check_only: a.check, json: a.json }),
            Err(e) => {
                eprintln!("kumi: {e}");
                2
            }
        },
        "components" => component::list(a.json),
        "add" => match find_root(a.dir.clone()) {
            Ok(root) => component::add(
                &root,
                &component::AddArgs {
                    name: a.rest.first().cloned(),
                    as_name: a.as_name.clone(),
                    set: a.set.clone(),
                    from: a.from.clone(),
                    layout: a.layout.clone(),
                    dry_run: a.dry_run,
                    json: a.json,
                    quiet_next: false,
                },
            ),
            Err(e) => {
                eprintln!("kumi: {e}");
                2
            }
        },
        "component" => match find_root(a.dir.clone()) {
            Ok(root) => component::command(
                &root,
                &component::ComponentArgs { rest: a.rest.clone(), from: a.from.clone(), keep: a.keep.clone(), dry_run: a.dry_run, json: a.json },
            ),
            Err(e) => {
                eprintln!("kumi: {e}");
                2
            }
        },
        "doctor" => doctor::run(a.dir.as_deref(), a.json),
        "version" => {
            if a.check || a.json {
                let root = find_root(a.dir.clone()).ok();
                self_update::check_version(root.as_deref(), a.check, a.from.as_deref(), a.json)
            } else {
                println!("{}", version());
                0
            }
        }
        "secrets" => secrets_cmd(&a),
        "jobs" => jobs_cmd(&a),
        "render" => render_cmd(&a),
        "docs" => mcp::docs_command(&a.rest),
        "mcp" => mcp::serve(a.dir.clone()),
        "password" => password(&a),
        "seal" => seal(&a),
        "pg" => pg::command(&a.rest),
        "clean" => clean_cmd(&a),
        "" | "help" | "--help" | "-h" => {
            print!("{}", help_for(a.rest.first().map_or("", String::as_str)));
            0
        }
        other => {
            // The help is a hundred lines: the one line that says what was wrong comes after
            // it, where it is still on the screen, with the command that was probably meant.
            let meant = match other {
                "dev" | "run" | "start" | "server" => Some("serve"),
                "generate" | "create" | "scaffold" => Some("new"),
                "lint" => Some("check"),
                "migration" | "migrations" => Some("migrate"),
                "doc" => Some("docs"),
                "health" | "setup" | "env-check" => Some("doctor"),
                _ => None,
            };
            eprintln!(
                "{HELP}\nkumi: unknown command `{other}`\n  fix: {}the commands are listed above (`kumi --help`)",
                meant.map(|m| format!("did you mean `kumi {m}`? ")).unwrap_or_default()
            );
            2
        }
    };
    std::process::exit(code);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_line_before_a_build_names_what_is_built() {
        let line = |deps, runtime, shards, of| building_line(&driver::Building { deps, runtime, shards, of });
        assert_eq!(line(false, false, 2, 3), "kumi serve: building 2 of 3 shards before it can start...");
        assert_eq!(line(false, false, 1, 1), "kumi serve: building 1 of 1 shard before it can start...");
        assert_eq!(line(false, true, 3, 3), "kumi serve: building the runtime, 3 of 3 shards before it can start...");
        // The one-time dependency build, which is the long wait, is said first.
        assert_eq!(
            line(true, true, 3, 3),
            "kumi serve: building the runtime's dependencies (SQLite: once per machine, the slow part), the runtime, 3 of 3 shards before it can start..."
        );
        // The runtime changed (a new kumi) and the app did not.
        assert_eq!(line(false, true, 0, 3), "kumi serve: building the runtime before it can start...");
    }
}
