//! The build driver. Kumi owns the build instead of handing it to cargo:
//!
//! - the runtime (with SQLite) is compiled once per machine and toolchain, then reused;
//! - each shard is one `rustc` call, and shards never depend on each other, so they build in parallel;
//! - every artifact is stored under the hash of exactly what went into it, shared by all
//!   checkouts on the machine. A new worktree compiles only the shards it changed, and a
//!   shard whose tests already passed with the same inputs is not run again.
use crate::codegen;
use crate::spec::App;
use kumi_rt::{checksum, sha};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Instant;

// Every `.rs` file under crates/kumi-rt/src, listed by build.rs.
include!(concat!(env!("OUT_DIR"), "/rt_src.rs"));
// `BUILD`: a checksum of everything this CLI was built from, worked out by build.rs. It is
// part of every key something is remembered under (here, in `pg` and in `migrate`), so that
// nothing one build of the CLI concluded is believed by another.
include!(concat!(env!("OUT_DIR"), "/fingerprint.rs"));
const RT_MANIFEST: &str = include_str!("../../kumi-rt/Cargo.toml");
const RT_LOCK: &str = include_str!("../../../Cargo.lock");

#[derive(Clone, Copy, PartialEq)]
pub enum Mode {
    Check,
    Test,
    Build,
}

pub struct Opts {
    pub release: bool,
    pub fresh: bool,
    pub filter: Option<String>,
    /// Shards the checks found problems in. They are not generated, compiled or tested; the
    /// others are, without waiting for them.
    pub skip: std::collections::BTreeSet<String>,
    /// When set, the only shards (`invoices`) and scripts (`invoices/send`) whose tests are
    /// compiled and run (test mode).
    pub only: Option<std::collections::BTreeSet<String>>,
}

impl Opts {
    /// Whether a script is part of this run (a filter on test names aside).
    pub fn takes(&self, shard: &str, script: &str) -> bool {
        !self.skip.contains(shard) && self.picks(shard, Some(script))
    }

    /// Whether `only` leaves anything of a shard to test, or a script of it.
    fn picks(&self, shard: &str, script: Option<&str>) -> bool {
        self.only.as_ref().is_none_or(|only| {
            only.contains(shard)
                || match script {
                    Some(name) => only.contains(&format!("{shard}/{name}")),
                    None => only.iter().any(|o| o.split_once('/').is_some_and(|(of, _)| of == shard)),
                }
        })
    }
}

/// What a run found out shard by shard, also when it ends in an error.
#[derive(Default)]
pub struct Detail {
    /// In build mode: told what the cache does not have, before the first compiler starts.
    /// Not called when everything is cached.
    pub before_build: Option<fn(&Building)>,
    /// Shards the compiler did not accept, with what it said.
    pub rejected: Vec<(String, String)>,
    /// Shards whose compiled tests ran, or were remembered as passed.
    pub tests: Vec<ShardTests>,
}

/// What a build is about to compile because the cache does not have it.
pub struct Building {
    /// The runtime's dependencies (SQLite): once per machine and toolchain, the slow part.
    pub deps: bool,
    pub runtime: bool,
    /// How many of the app's shards, and how many it has.
    pub shards: usize,
    pub of: usize,
}

/// How the compiled tests of one shard ended.
pub struct ShardTests {
    pub shard: String,
    /// Not run now: this binary passed all its tests before, with the same inputs.
    pub remembered: bool,
    /// The tests that ran now, by the name libtest gives them (`<script>::tests::<function>`).
    pub passed: Vec<String>,
    pub failed: Vec<String>,
}

/// Called in test mode with the shards whose compiled tests are about to be built and run
/// (not those remembered as passed), before the compiler starts.
pub type BeforeTests<'a> = &'a (dyn Fn(&[String]) + Sync);

/// A filter of `kumi test`, read against the app's shards: the one shard it names, and
/// the part of a test name it asks for. A filter is a shard (`invoices`), a script
/// (`invoices/send`), any part of a test name, or a script and a test of it as they are
/// reported (`invoices/send::tests::example_1_sends_it`).
pub fn read_filter(filter: Option<&str>, shards: &[&str]) -> (Option<String>, Option<String>) {
    match filter {
        None => (None, None),
        Some(f) if shards.contains(&f) => (Some(f.to_string()), None),
        Some(f) => match f.split_once('/') {
            Some((sh, test)) if shards.contains(&sh) && test.contains("::") => (Some(sh.to_string()), Some(test.to_string())),
            Some((sh, script)) if shards.contains(&sh) => (Some(sh.to_string()), Some(format!("{script}::"))),
            _ => (None, Some(f.to_string())),
        },
    }
}

/// The scripts of a shard whose tests are built for a filter on the name: the one it names, or
/// all of them, because part of a test's name can be in any. What is built before the shards
/// (the helpers they use) is chosen by the same rule.
fn scripts_to_run<'a, T>(shard: &str, scripts: &'a [T], name: impl Fn(&T) -> &String, name_filter: Option<&str>) -> Vec<&'a T> {
    let named = |x: &&T| {
        let (sname, Some(f)) = (name(x), name_filter) else { return true };
        let is = |n: &str| f.strip_prefix(n).is_some_and(|rest| rest.is_empty() || rest.starts_with("::"));
        is(sname) || (shard == "helpers" && is(&format!("{sname}_test")))
    };
    let some: Vec<&T> = scripts.iter().filter(named).collect();
    if some.is_empty() { scripts.iter().collect() } else { some }
}

pub struct Rt {
    pub rlib: PathBuf,
    /// Size-optimized companion library (`libkumi_rt_cold.rlib`, holding `dash` and `setup`)
    /// built alongside `libkumi_rt.rlib` for release builds.
    pub cold_rlib: Option<PathBuf>,
    pub deps: PathBuf,
    pub key: String,
    /// The compiler the runtime was built with, which builds everything that links against it.
    pub rustc: PathBuf,
    /// The linker of development and test builds, when it is not the compiler's default.
    pub linker: Option<Linker>,
    /// Optional faster/tighter linker for Linux release binaries (`mold` with `--icf=safe`).
    pub release_linker: Option<Linker>,
    /// True when `rlib` is a dynamic library (`libkumi_rt.so` / `.dylib`) linked with
    /// `-C prefer-dynamic` for fast dev/test linking.
    pub dylib: bool,
    /// `<sysroot>/lib/rustlib/<host>/lib`, embedded as an rpath for dynamically linked tests.
    pub sysroot_lib: Option<PathBuf>,
}

/// Cached logical CPU count (avoids repeated cgroup/sysfs probes in `available_parallelism`).
pub fn available_cpus() -> usize {
    static CPUS: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
    *CPUS.get_or_init(|| std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4))
}

#[derive(Default)]
pub struct Report {
    pub built: usize,
    pub cached: usize,
    pub tests_run: usize,
    pub tests_cached: usize,
    pub tests_passed: usize,
    pub rt_built: bool,
    pub binary: Option<PathBuf>,
    /// Shards left out by this run because generating their code found a problem (reported
    /// in the diagnostics), besides those the caller asked to skip.
    pub skipped: Vec<String>,
    /// How many shards were generated and handed to the compiler.
    pub shards: usize,
    /// For a build: the key each shard's library and the binary are stored under in the cache
    /// (`(unit name, key)`, the binary last), and the key of the runtime they were compiled
    /// against. A release manifest records them.
    pub artifacts: Vec<(String, String)>,
    pub rt_key: String,
    /// First line of `rustc -vV` from the toolchain used for this run (avoids re-spawning `rustc -V`).
    pub rustc_version: String,
}

fn cache_dir_from(kumi_cache: Option<String>, xdg_cache: Option<String>, home: Option<String>) -> PathBuf {
    if let Some(d) = kumi_cache.filter(|s| !s.trim().is_empty()) {
        return PathBuf::from(d);
    }
    if let Some(xdg) = xdg_cache.filter(|s| !s.trim().is_empty()) {
        return PathBuf::from(xdg).join("kumi");
    }
    let base = home.filter(|s| !s.trim().is_empty()).unwrap_or_else(|| "/tmp".into());
    PathBuf::from(base).join(".cache").join("kumi")
}

pub fn cache_dir() -> PathBuf {
    #[cfg(not(test))]
    {
        static DIR: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
        DIR.get_or_init(|| {
            let dir = cache_dir_from(kumi_rt::run::env_kumi("KUMI_CACHE"), std::env::var("XDG_CACHE_HOME").ok(), std::env::var("HOME").ok());
            if let Err(why) = private_cache(&dir) {
                eprintln!("kumi: {why}");
                std::process::exit(1);
            }
            dir
        })
        .clone()
    }
    #[cfg(test)]
    {
        let dir = cache_dir_from(kumi_rt::run::env_kumi("KUMI_CACHE"), std::env::var("XDG_CACHE_HOME").ok(), std::env::var("HOME").ok());
        static PRIVATE: std::sync::Once = std::sync::Once::new();
        PRIVATE.call_once(|| {
            if let Err(why) = private_cache(&dir) {
                eprintln!("kumi: {why}");
                std::process::exit(1);
            }
        });
        dir
    }
}

/// Make the cache folder if it is not there, for this user only (mode 0700), and refuse one
/// that is there and is not this user's alone: owned by someone else, or writable by the
/// group or by everyone. Whoever can write into the cache can swap a compiled library for
/// another, and kumi links what it finds there into the app. `Err` is the whole message.
#[cfg(unix)]
fn private_cache(dir: &Path) -> Result<(), String> {
    use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
    let shown = dir.display();
    let own = "or set KUMI_CACHE to a folder of your own (kumi makes it, for you alone)";
    if !dir.exists() {
        // New folders on the way get the same mode: nothing kumi makes is open to others.
        return match std::fs::DirBuilder::new().recursive(true).mode(0o700).create(dir) {
            Ok(()) => Ok(()),
            // Another kumi made it at the same moment: looked at below.
            Err(_) if dir.is_dir() => private_cache(dir),
            Err(e) => Err(format!("cannot create the cache folder {shown}: {e}\n  fix: make its parent writable for you, {own}")),
        };
    }
    let meta = std::fs::metadata(dir).map_err(|e| format!("cannot look at the cache folder {shown}: {e}\n  fix: {own}"))?;
    if !meta.is_dir() {
        return Err(format!("the cache folder {shown} is not a folder\n  fix: remove that file, {own}"));
    }
    let mode = meta.permissions().mode() & 0o7777;
    // Fast path on Linux: `/proc/self` reports this process's effective UID in a single statx
    // without touching `/dev/urandom` or creating/unlinking a probe file on every invocation.
    let mine = {
        #[cfg(target_os = "linux")]
        let fast = std::fs::metadata("/proc/self").map(|m| m.uid());
        #[cfg(not(target_os = "linux"))]
        let fast: std::io::Result<u32> = Err(std::io::Error::other("no procfs"));
        fast.or_else(|_| {
            let probe = dir.join(format!(".kumi-owner-{}-{:x}", std::process::id(), kumi_rt::run::fresh_seed()));
            let r = std::fs::OpenOptions::new().write(true).create_new(true).open(&probe).and_then(|f| f.metadata()).map(|m| m.uid());
            let _ = std::fs::remove_file(&probe);
            r
        })
    };
    match mine {
        Ok(uid) if uid == meta.uid() => {}
        _ => {
            return Err(format!(
                "the cache folder {shown} does not belong to you. kumi compiles your apps from what is in its cache, so the folder must be yours alone\n  fix: sudo chown -R \"$(id -un)\" {shown} && chmod 700 {shown}, {own}"
            ));
        }
    }
    if mode & 0o022 != 0 {
        return Err(format!(
            "the cache folder {shown} can be written by {} (mode {mode:o}). kumi compiles your apps from what is in its cache, so nobody else may write there\n  fix: chmod 700 {shown}, {own}",
            if mode & 0o002 != 0 { "every user of this machine" } else { "its group" }
        ));
    }
    Ok(())
}

#[cfg(not(unix))]
fn private_cache(dir: &Path) -> Result<(), String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("cannot create the cache folder {}: {e}", dir.display()))
}

/// The oldest Rust that compiles what kumi generates (the workspace's `rust-version`).
const MIN_RUST: (u32, u32) = (1, 98);

/// The compiler this run uses, and what it says it is.
pub struct Toolchain {
    /// What is executed for every compilation. When the `rustc` on the PATH is rustup's proxy,
    /// this is the `rustc` of the toolchain the proxy picks for the app folder, so every call
    /// of one run goes to one compiler; a `rustc` of any other kind is run as it was found.
    pub rustc: PathBuf,
    /// `rustc -vV` of `rustc`: part of every key, through the runtime's.
    pub vv: String,
    /// The linker for development and test builds, when a faster one than the compiler's
    /// default is installed.
    pub linker: Option<Linker>,
    /// Optional `mold` linker for Linux release binaries (avoids `rust-lld` keeping dead
    /// `.gcc_except_table` entries without LTO and folds identical cold functions safely).
    pub release_linker: Option<Linker>,
    /// The app folder and the environment `rustc` was found for.
    root: PathBuf,
    env: Env,
}

impl Toolchain {
    /// `<sysroot>/lib/rustlib/<host>/lib` when it sits beside `self.rustc` (standard rustup
    /// layout), without spawning a subprocess. Used to enable dynamic linking for dev/test builds.
    fn sysroot_lib(&self) -> Option<PathBuf> {
        if !cfg!(unix) {
            return None;
        }
        let host = self.vv.lines().find_map(|l| l.strip_prefix("host: "))?.trim();
        let lib = self.rustc.parent()?.parent()?.join("lib").join("rustlib").join(host).join("lib");
        lib.is_dir().then_some(lib)
    }

    /// The `cargo` to build the runtime's dependencies with: the one that belongs to `rustc`,
    /// which lies beside it or, when `rustc` is a program that runs a compiler, beside that
    /// compiler. Only when there is none there is it the `cargo` on the PATH. Whichever it is,
    /// it is told to compile with `rustc` and nothing else (`runtime_deps`).
    fn cargo(&self) -> PathBuf {
        let named = |dir: &Path| dir.join("cargo").with_extension(self.rustc.extension().unwrap_or_default());
        let beside = self.rustc.parent().map(named).filter(|c| is_program(c));
        let of_compiler = || {
            let sysroot = self.env.ask(&self.rustc, &["--print", "sysroot"], &self.root).ok().flatten()?;
            Some(named(&Path::new(sysroot.trim()).join("bin"))).filter(|c| is_program(c))
        };
        beside.or_else(of_compiler).or_else(|| self.env.which("cargo", &self.root)).unwrap_or_else(|| PathBuf::from("cargo"))
    }
}

/// A linker other than the compiler's default.
#[derive(Clone, Debug, PartialEq)]
pub struct Linker {
    /// What `rustc` is told.
    pub args: Vec<String>,
    /// What it says it is. Part of the key of everything linked with it.
    pub id: String,
}

/// What of the environment decides which compiler runs. Read once per run, and handed to
/// every question asked of a compiler, so that the answer is about that environment.
#[derive(Clone, Default)]
struct Env {
    vars: std::collections::BTreeMap<&'static str, std::ffi::OsString>,
}

/// `PATH` and `HOME` find the programs; the `RUSTUP_` ones steer rustup's proxy; the rest
/// decide which shared libraries a program loads.
const ENV_NAMES: [&str; 9] = [
    "PATH",
    "HOME",
    "RUSTUP_HOME",
    "RUSTUP_TOOLCHAIN",
    "LD_LIBRARY_PATH",
    "LD_PRELOAD",
    "DYLD_LIBRARY_PATH",
    "DYLD_FALLBACK_LIBRARY_PATH",
    "DYLD_INSERT_LIBRARIES",
];

impl Env {
    fn real() -> Env {
        Env { vars: ENV_NAMES.iter().filter_map(|n| Some((*n, std::env::var_os(n)?))).collect() }
    }

    fn get(&self, name: &str) -> Option<&std::ffi::OsStr> {
        self.vars.get(name).map(|v| v.as_os_str())
    }

    fn text(&self, name: &str) -> String {
        self.get(name).map(|v| v.to_string_lossy().into_owned()).unwrap_or_default()
    }

    /// Run `program` in this environment and return what it printed, when it succeeded.
    fn ask(&self, program: &Path, args: &[&str], dir: &Path) -> std::io::Result<Option<String>> {
        let mut cmd = Command::new(program);
        cmd.args(args).current_dir(dir);
        for n in ENV_NAMES {
            match self.get(n) {
                Some(v) => cmd.env(n, v),
                None => cmd.env_remove(n),
            };
        }
        let out = cmd.output()?;
        Ok(out.status.success().then(|| String::from_utf8_lossy(&out.stdout).into_owned()))
    }

    /// The first program called `name` on the PATH, as the system finds it for a process
    /// started in `root`: an entry of the PATH that is not absolute is a folder under `root`.
    fn which(&self, name: &str, root: &Path) -> Option<PathBuf> {
        if !cfg!(unix) {
            return None;
        }
        std::env::split_paths(self.get("PATH").unwrap_or_default()).map(|dir| root.join(dir).join(name)).find(|p| is_program(p))
    }
}

#[cfg(unix)]
fn is_program(p: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(p).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
}

#[cfg(not(unix))]
fn is_program(_: &Path) -> bool {
    false
}

/// What the file system says about the file at `p`, enough that another file in its place, or
/// other bytes in it, cannot give the same line: where it really lies, its size, when its
/// content and when its entry last changed, and which file it is. The time an entry changed
/// cannot be set by a program, so a file put there with its old times is still told apart.
#[cfg(unix)]
fn file_stamp_real(real: &Path) -> Option<String> {
    use std::os::unix::fs::MetadataExt;
    let m = std::fs::metadata(real).ok()?;
    Some(format!("{} {} {}.{:09} {}.{:09} {}:{}", real.display(), m.len(), m.mtime(), m.mtime_nsec(), m.ctime(), m.ctime_nsec(), m.dev(), m.ino()))
}

#[cfg(unix)]
fn file_stamp(p: &Path) -> Option<String> {
    let real = p.canonicalize().ok()?;
    file_stamp_real(&real)
}

#[cfg(not(unix))]
fn file_stamp_real(_: &Path) -> Option<String> {
    None
}

#[cfg(not(unix))]
fn file_stamp(_: &Path) -> Option<String> {
    None
}

/// The compiler lives in shared libraries next to its `rustc` (`<toolchain>/lib`), so they are
/// part of what it is: this is `file_stamp` of the `rustc` and of each of them, and of any
/// library of the same name in a folder the loader would look in first. `None` unless both
/// the compiler's own library and LLVM's are found beside it, as in a toolchain installed by
/// rustup (a compiler laid out another way, or one that uses an LLVM installed somewhere else):
/// then there is nothing here that would notice a part of it being replaced, and the compiler
/// is asked on every run.
fn compiler_stamp(rustc: &Path, env: &Env) -> Option<String> {
    let mut lines = vec![file_stamp(rustc)?];
    let lib = rustc.parent()?.parent()?.join("lib");
    let mut names: Vec<std::ffi::OsString> = std::fs::read_dir(&lib)
        .ok()?
        .flatten()
        .map(|e| e.file_name())
        .filter(|n| {
            let n = n.to_string_lossy();
            n.starts_with("librustc_driver") || n.starts_with("libLLVM")
        })
        .collect();
    names.sort();
    if !["librustc_driver", "libLLVM"].iter().all(|part| names.iter().any(|n| n.to_string_lossy().starts_with(part))) {
        return None;
    }
    for n in &names {
        lines.push(file_stamp(&lib.join(n))?);
    }
    for var in ["LD_LIBRARY_PATH", "DYLD_LIBRARY_PATH", "DYLD_FALLBACK_LIBRARY_PATH"] {
        for dir in std::env::split_paths(env.get(var).unwrap_or_default()) {
            for n in &names {
                if let Some(s) = file_stamp(&dir.join(n)) {
                    lines.push(format!("{var}: {s}"));
                }
            }
        }
    }
    Some(lines.join("\n"))
}

/// True when `real` (already canonicalized) is rustup's proxy.
fn is_rustup_proxy_real(real: &Path) -> bool {
    if real.file_stem().is_some_and(|n| n == "rustup") {
        return true;
    }
    // Installed as a hard link next to `rustup`.
    let beside = real.with_file_name("rustup").with_extension(real.extension().unwrap_or_default());
    same_file(real, &beside)
}

#[cfg(unix)]
fn same_file(a: &Path, b: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    match (std::fs::metadata(a), std::fs::metadata(b)) {
        (Ok(a), Ok(b)) => a.dev() == b.dev() && a.ino() == b.ino(),
        _ => false,
    }
}

#[cfg(not(unix))]
fn same_file(_: &Path, _: &Path) -> bool {
    false
}

/// Everything rustup's proxy reads to choose a toolchain for a program run in `root`:
/// `RUSTUP_TOOLCHAIN`, its settings file (the default toolchain and the folders with an
/// override), and the nearest `rust-toolchain` or `rust-toolchain.toml` in `root` or above it.
/// With all of it unchanged the proxy picks the toolchain of the same name.
fn rustup_inputs(root: &Path, env: &Env) -> String {
    let home = match env.get("RUSTUP_HOME").filter(|h| !h.is_empty()) {
        Some(h) => PathBuf::from(h),
        None => PathBuf::from(env.get("HOME").unwrap_or_default()).join(".rustup"),
    };
    let read = |p: &Path| match std::fs::read(p) {
        Ok(bytes) => format!("{} bytes: {}", bytes.len(), String::from_utf8_lossy(&bytes)),
        Err(_) => "none".to_string(),
    };
    let mut s = format!(
        "RUSTUP_TOOLCHAIN={}\nhome={}\nsettings={}\nfallback={}\n",
        env.text("RUSTUP_TOOLCHAIN"),
        home.display(),
        read(&home.join("settings.toml")),
        read(Path::new("/etc/rustup/settings.toml"))
    );
    // A toolchain's name is a folder in `toolchains`, or a link to a folder somewhere else.
    let mut names: Vec<String> = std::fs::read_dir(home.join("toolchains"))
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| format!("{}{}", e.file_name().to_string_lossy(), std::fs::read_link(e.path()).map(|to| format!(" -> {}", to.display())).unwrap_or_default()))
        .collect();
    names.sort();
    s.push_str(&format!("toolchains={}\n", names.join(", ")));
    for dir in root.ancestors() {
        let files = [dir.join("rust-toolchain"), dir.join("rust-toolchain.toml")];
        if files.iter().any(|f| f.exists()) {
            for f in &files {
                s.push_str(&format!("{}={}\n", f.display(), read(f)));
            }
            break;
        }
    }
    s
}

/// In a record, in place of a compiler: the `rustc` on the PATH is one to ask on every run.
/// In place of a compiler's stamp: that compiler is to be asked on every run.
const ASK: &str = "ask";
const NO_RUSTC: &str = "install Rust (https://rustup.rs) and make sure `rustc` is on the PATH";

/// Which compiler this run uses, after making sure there is one and that it is new enough.
///
/// An app is compiled by whatever `rustc` is first on the PATH, which outside this repository
/// is not pinned by anything, and what it says it is (`rustc -vV`) is part of every key. Asking
/// costs a process on every run (15 to 20 ms), so the answer is kept, under everything that
/// decides which compiler runs, and believed only while the compiler's own files are the ones
/// the answer came from. Where that cannot be made certain, the compiler is asked, as before.
pub fn toolchain(root: &Path) -> Result<Toolchain, String> {
    toolchain_for(root, true, true)
}

fn toolchain_for(root: &Path, need_dev_linker: bool, need_release_linker: bool) -> Result<Toolchain, String> {
    toolchain_in_for(root, &Env::real(), &cache_dir(), BUILD, need_dev_linker, need_release_linker)
}

#[cfg(test)]
fn toolchain_in(root: &Path, env: &Env, cache: &Path, build: &str) -> Result<Toolchain, String> {
    toolchain_in_for(root, env, cache, build, true, true)
}

fn validate_want_linker(want: Option<&str>) -> Result<Option<&str>, String> {
    let want = want.map(str::trim).filter(|w| !w.is_empty());
    if !matches!(want, None | Some("default" | "lld" | "mold")) {
        return Err(format!(
            "KUMI_LINKER is `{}`\n  fix: it can be `default` (the compiler's own), `lld` or `mold`; unset, kumi chooses",
            want.unwrap_or_default()
        ));
    }
    Ok(want)
}

fn toolchain_in_for(root: &Path, env: &Env, cache: &Path, build: &str, need_dev_linker: bool, need_release_linker: bool) -> Result<Toolchain, String> {
    let want_linker_raw = std::env::var("KUMI_LINKER").ok();
    let want_linker = validate_want_linker(want_linker_raw.as_deref())?;
    let probe_release = need_release_linker && cfg!(target_os = "linux") && want_linker != Some("default");
    // On Linux release builds, probing `mold` and `getconf GNU_LIBC_VERSION` does not depend on
    // `rustc`, so run it concurrently with `compiler()` (saves ~10 ms on a cold cache).
    let (comp_res, release_linker) = if probe_release {
        std::thread::scope(|s| {
            let h = s.spawn(|| release_linker(root, env, cache, build, Path::new(""), "", want_linker));
            let c = compiler(root, env, cache, build);
            (c, h.join().ok().flatten())
        })
    } else {
        (compiler(root, env, cache, build), None)
    };
    let (rustc, vv) = comp_res?;
    if let Some(found) = too_old(&vv) {
        return Err(format!(
            "the Rust on the PATH is {found}, and kumi needs {}.{} or newer\n  fix: rustup update stable (or `rustup default {}.{}`), then run this again",
            MIN_RUST.0, MIN_RUST.1, MIN_RUST.0, MIN_RUST.1
        ));
    }
    let dev_linker = if need_dev_linker { linker(root, env, cache, build, &rustc, &vv, want_linker)? } else { None };
    Ok(Toolchain { rustc, vv, linker: dev_linker, release_linker, root: root.to_path_buf(), env: env.clone() })
}

/// The `rustc` to run, by its full path wherever the PATH can be read, and its `rustc -vV`.
fn compiler(root: &Path, env: &Env, cache: &Path, build: &str) -> Result<(PathBuf, String), String> {
    let no_rustc = |e: &dyn std::fmt::Display| format!("cannot run rustc: {e}\n  fix: {NO_RUSTC}; kumi needs Rust {}.{} or newer", MIN_RUST.0, MIN_RUST.1);
    // Asked through the PATH on every run, as before there was anything to remember.
    let asked = |program: &Path| -> Result<(PathBuf, String), String> {
        match env.ask(program, &["-vV"], root) {
            Ok(Some(vv)) => Ok((program.to_path_buf(), vv)),
            Ok(None) => Err("rustc -vV failed".into()),
            Err(e) => Err(no_rustc(&e)),
        }
    };
    if !cfg!(unix) {
        return asked(Path::new("rustc"));
    }
    let Some(found) = env.which("rustc", root) else { return Err(no_rustc(&"there is no `rustc` on the PATH")) };
    let Ok(real_found) = found.canonicalize() else { return asked(&found) };
    let proxy = is_rustup_proxy_real(&real_found);
    let Some(found_stamp) = file_stamp_real(&real_found) else { return asked(&found) };
    // Everything that decides which compiler a `rustc` typed in `root` is.
    let mut known = format!("{build}\nroot={}\nrustc={found_stamp}\n", root.display());
    if proxy {
        known.push_str(&rustup_inputs(root, env));
    }
    for n in ENV_NAMES.iter().filter(|n| n.starts_with("LD_") || n.starts_with("DYLD_")) {
        known.push_str(&format!("{n}={}\n", env.text(n)));
    }
    let record = cache.join("toolchain").join(key_of(&[&known]));
    // A record is three parts: the compiler, its stamp when it was asked, what it said.
    if let Ok(text) = std::fs::read_to_string(&record) {
        let mut parts = text.splitn(3, "\n--\n");
        if let (Some(bin), Some(stamp), Some(vv)) = (parts.next(), parts.next(), parts.next()) {
            if bin == ASK {
                return asked(&found);
            }
            let bin = PathBuf::from(bin);
            // Which compiler it is, is known; what it says it is, could not be kept.
            if stamp == ASK && is_program(&bin) && compiler_stamp(&bin, env).is_none() {
                return asked(&bin);
            }
            if !vv.is_empty() && compiler_stamp(&bin, env).as_deref() == Some(stamp) {
                return Ok((bin, vv.to_string()));
            }
        }
    }
    // Not known, or no longer the files the record was made from: ask. The proxy is asked
    // where the toolchain it picks lies, and that toolchain's own `rustc` is the one used.
    // A `rustc` that is neither the proxy nor the compiler itself (a script that wraps one, a
    // shim of another tool) is run as it is and asked every time: what it runs is its business.
    // When `found` is the rustup proxy, overlap `--print sysroot` and `-vV` in parallel so
    // cold toolchain discovery takes one rustc launch instead of two sequentially.
    let (sysroot_res, proxy_vv) = if proxy {
        std::thread::scope(|s| {
            let h_vv = s.spawn(|| asked(&found));
            let sys = env.ask(&found, &["--print", "sysroot"], root);
            (sys, Some(h_vv.join().unwrap()))
        })
    } else {
        (env.ask(&found, &["--print", "sysroot"], root), None)
    };
    let sysroot = match sysroot_res {
        Ok(Some(s)) => PathBuf::from(s.trim()),
        Ok(None) => return proxy_vv.unwrap_or_else(|| asked(&found)),
        Err(e) => return Err(no_rustc(&e)),
    };
    let bin = sysroot.join("bin").join(found.file_name().unwrap_or_default());
    let itself = bin.canonicalize().is_ok_and(|b| b == real_found);
    let keep = |text: String| {
        let _ = std::fs::create_dir_all(record.parent().unwrap_or(cache));
        let part = record.with_extension(format!("{}", std::process::id()));
        if std::fs::write(&part, text).is_ok() {
            let _ = std::fs::rename(&part, &record);
        }
    };
    if !(proxy && is_program(&bin)) && !itself {
        // Which kind of program the file on the PATH is does not change while the file does not.
        if !proxy {
            keep(format!("{ASK}\n--\n\n--\n"));
        }
        return proxy_vv.unwrap_or_else(|| asked(&found));
    }
    if let Some(vv_res) = proxy_vv {
        let (_, vv) = vv_res?;
        if file_stamp_real(&real_found).as_deref() == Some(found_stamp.as_str()) {
            match compiler_stamp(&bin, env) {
                Some(stamp) => keep(format!("{}\n--\n{stamp}\n--\n{vv}", bin.display())),
                None => keep(format!("{}\n--\n{ASK}\n--\n", bin.display())),
            }
        }
        return Ok((bin, vv));
    }
    // The stamp is taken before the question and again after it: an answer is kept only if
    // the files it came from were the same throughout.
    let before = compiler_stamp(&bin, env);
    let (_, vv) = asked(&bin)?;
    match before {
        Some(stamp) if compiler_stamp(&bin, env).as_ref() == Some(&stamp) => keep(format!("{}\n--\n{stamp}\n--\n{vv}", bin.display())),
        Some(_) => {}
        // A compiler that cannot be watched: which one it is, is kept (everything that
        // decides that is in the record's name), and it is asked what it is on every run.
        None => keep(format!("{}\n--\n{ASK}\n--\n", bin.display())),
    }
    Ok((bin, vv))
}

/// The host on which the compiler links with the `lld` in its toolchain without being told.
const LLD_BY_DEFAULT: &str = "x86_64-unknown-linux-gnu";

/// A faster linker for development and test builds than the compiler's default, where there
/// is one (Linux only).
///
/// Measured on this toolchain's host with the default switched off: the system linker made an
/// edit-and-test loop twice as long as `lld` does (360 ms against 173 for a three-script
/// shard), and `mold` was level with `lld`, never ahead. So: where the compiler already links
/// with its toolchain's `lld`, nothing is added. On another host the toolchain's `lld` is
/// used; a toolchain that ships none gets `mold` if it is installed. `want` (`KUMI_LINKER`)
/// overrides that: `default`, `lld` or `mold`.
///
/// A linker is used only if the C compiler that `rustc` links through answers with that
/// linker's version when told to use it: asked once per linker and C compiler (it is a
/// process), and remembered under their stamps. What it answered is part of the key of
/// everything linked with it.
fn linker(root: &Path, env: &Env, cache: &Path, build: &str, rustc: &Path, vv: &str, want: Option<&str>) -> Result<Option<Linker>, String> {
    let want = want.map(str::trim).filter(|w| !w.is_empty());
    if !matches!(want, None | Some("default" | "lld" | "mold")) {
        return Err(format!(
            "KUMI_LINKER is `{}`\n  fix: it can be `default` (the compiler's own), `lld` or `mold`; unset, kumi chooses",
            want.unwrap_or_default()
        ));
    }
    if !cfg!(target_os = "linux") || want == Some("default") {
        return Ok(None);
    }
    let asked_for = |what: &str| format!("KUMI_LINKER=`{}`, and {what}\n  fix: unset KUMI_LINKER, or install what is missing", want.unwrap_or_default());
    let Some(cc) = env.which("cc", root) else {
        return if want.is_some() { Err(asked_for("there is no `cc` on the PATH to link through")) } else { Ok(None) };
    };
    // What cc is told, the files that are the linker, and how its version line begins.
    type Candidate = (Vec<String>, Vec<PathBuf>, &'static str);
    let host = vv.lines().find_map(|l| l.strip_prefix("host: ")).unwrap_or_default().trim();
    let lld: Option<Candidate> = rustc.parent().and_then(|b| b.parent()).filter(|_| !host.is_empty()).and_then(|sysroot| {
        let bin = sysroot.join("lib").join("rustlib").join(host).join("bin");
        // `gcc-ld/ld.lld` is what cc finds under `-B`; it runs `rust-lld` beside the folder.
        let (wrapper, lld) = (bin.join("gcc-ld").join("ld.lld"), bin.join("rust-lld"));
        (is_program(&wrapper) && is_program(&lld))
            .then(|| (vec!["-fuse-ld=lld".into(), format!("-B{}", bin.join("gcc-ld").display())], vec![wrapper, lld], "LLD "))
    });
    let mold: Option<Candidate> = env.which("mold", root).map(|mold| (vec!["-fuse-ld=mold".into()], vec![mold], "mold "));
    let candidates: Vec<Candidate> = match want {
        Some("lld") => lld.into_iter().collect(),
        Some("mold") => mold.into_iter().collect(),
        // The compiler uses its toolchain's lld by itself here.
        _ if lld.is_some() && host == LLD_BY_DEFAULT => Vec::new(),
        _ => lld.into_iter().chain(mold).collect(),
    };
    for (args, files, line) in candidates {
        let Some(mut stamps) = file_stamp(&cc).map(|cc| vec![build.to_string(), cc, args.join(" ")]) else { continue };
        stamps.extend(files.iter().filter_map(|f| file_stamp(f)));
        let record = cache.join("toolchain").join(format!("linker-{}", key_of(&stamps.iter().map(|s| s.as_str()).collect::<Vec<_>>())));
        let id = match std::fs::read_to_string(&record) {
            Ok(id) => id,
            Err(_) => {
                // `cc <args> -Wl,--version` prints the linker's version line when cc can use it.
                let ask: Vec<&str> = args.iter().map(|a| a.as_str()).chain(["-Wl,--version"]).collect();
                let said = env.ask(&cc, &ask, root).ok().flatten().unwrap_or_default();
                let id = said.lines().find(|l| l.starts_with(line)).unwrap_or_default().trim().to_string();
                let _ = std::fs::create_dir_all(record.parent().unwrap_or(cache));
                let part = record.with_extension(format!("{}", std::process::id()));
                if std::fs::write(&part, &id).is_ok() {
                    let _ = std::fs::rename(&part, &record);
                }
                id
            }
        };
        if !id.is_empty() {
            return Ok(Some(Linker { args: args.iter().flat_map(|a| ["-C".to_string(), format!("link-arg={a}")]).collect(), id }));
        }
    }
    match want {
        Some("lld") => Err(asked_for("the Rust toolchain ships no lld that `cc` can use")),
        Some(_) => Err(asked_for("there is no mold that `cc` can use")),
        None => Ok(None),
    }
}

/// The linker of a release binary on Linux: mold, folding functions that came out the same,
/// where there is a mold, and else the compiler's own (lld can fold them too, but only by a
/// table that rustc does not write: `--icf=safe` changed nothing there). Either packs the
/// relative relocations (a word per 63 pointers instead of 24 bytes for each: 98 KB of the
/// smallest app) where the C library this binary is linked against can read them. `None`
/// changes nothing of the compiler's own link.
/// `--icf=safe` arrived in mold 1.1; older builds such as Ubuntu 22.04's mold 1.0.3 only accept `all`/`none`.
fn mold_supports_icf_safe(id: &str) -> bool {
    let Some(ver) = id.strip_prefix("mold ").and_then(|s| s.split_whitespace().next()) else { return false };
    let mut parts = ver.split('.');
    let major: u32 = parts.next().and_then(|p| p.parse().ok()).unwrap_or(0);
    let minor: u32 = parts.next().and_then(|p| p.parse().ok()).unwrap_or(0);
    (major, minor) >= (1, 1)
}

fn release_linker(root: &Path, env: &Env, cache: &Path, build: &str, rustc: &Path, vv: &str, want: Option<&str>) -> Option<Linker> {
    if !cfg!(target_os = "linux") || want == Some("default") {
        return None;
    }
    let mold = if want == Some("lld") { None } else { linker(root, env, cache, build, rustc, vv, Some("mold")).ok().flatten() };
    let mut l = match mold {
        Some(mut l) => {
            if mold_supports_icf_safe(&l.id) {
                l.args.extend(["-C".into(), "link-arg=-Wl,--icf=safe".into()]);
                l.id.push_str(" +icf=safe");
            }
            l
        }
        None => Linker { args: Vec::new(), id: "the compiler's own linker".into() },
    };
    if reads_packed_relocs(root, env, cache, build) {
        l.args.extend(["-C".into(), "link-arg=-Wl,-z,pack-relative-relocs".into()]);
        l.id.push_str(" +pack-relative-relocs");
    }
    Some(l).filter(|l| !l.args.is_empty())
}

/// Whether this system's C library is a glibc that reads packed relative relocations (2.36).
/// The binary then asks for one as new; a release is built on a system whose glibc is not
/// newer than the server's (`docs/deploy.md`), so the server has it too. Asked once, and the
/// answer kept while the program that gave it is the same file.
fn reads_packed_relocs(root: &Path, env: &Env, cache: &Path, build: &str) -> bool {
    let Some(getconf) = env.which("getconf", root) else { return false };
    let Some(stamp) = file_stamp(&getconf) else { return false };
    let record = cache.join("toolchain").join(format!("libc-{}", key_of(&[build, &stamp])));
    let said = std::fs::read_to_string(&record).unwrap_or_else(|_| {
        let said = env.ask(&getconf, &["GNU_LIBC_VERSION"], root).ok().flatten().unwrap_or_default();
        let _ = std::fs::create_dir_all(record.parent().unwrap_or(cache));
        let part = record.with_extension(format!("{}", std::process::id()));
        if std::fs::write(&part, &said).is_ok() {
            let _ = std::fs::rename(&part, &record);
        }
        said
    });
    glibc_reads_packed_relocs(&said)
}

/// `reads_packed_relocs`, of what `getconf GNU_LIBC_VERSION` printed (`glibc 2.39`).
fn glibc_reads_packed_relocs(said: &str) -> bool {
    let mut parts = said.trim().strip_prefix("glibc ").unwrap_or_default().split('.').map(|n| n.parse::<u32>().unwrap_or(0));
    (parts.next().unwrap_or(0), parts.next().unwrap_or(0)) >= (2, 36)
}

/// The release named in `rustc -vV` when it is older than `MIN_RUST`. A release line that
/// cannot be read is let through: the compiler will say what it cannot do.
fn too_old(vv: &str) -> Option<String> {
    let release = vv.lines().find_map(|l| l.strip_prefix("release: "))?.trim();
    let mut parts = release.split(['.', '-']);
    let major: u32 = parts.next()?.parse().ok()?;
    let minor: u32 = parts.next()?.parse().ok()?;
    ((major, minor) < MIN_RUST).then(|| release.to_string())
}

fn key_of(parts: &[&str]) -> String {
    let mut h = checksum::Sha256::default();
    for p in parts {
        h.update(&(p.len() as u64).to_le_bytes());
        h.update(p.as_bytes());
    }
    sha::hex(&h.finish())[..32].to_string()
}

/// A directory used as a mutex between processes. Its holder keeps both a kernel advisory
/// lock (`<dir>/held`, released immediately by the OS if the process crashes or is SIGKILL'd)
/// and the directory's modification time fresh; a lock whose kernel lock was released or whose
/// time stands still belongs to a dead process, and whoever waits for it takes it over. The
/// holder's name is written inside (`<dir>/owner`), so a holder that was only stopped for a
/// while can tell afterwards that it was taken over (`still_held`), and does not remove a lock
/// that has become someone else's.
struct Lock {
    dir: PathBuf,
    owner: String,
    alive: std::sync::Arc<std::sync::atomic::AtomicBool>,
    _held: Option<std::fs::File>,
}

/// How long a wait for a lock is silent. After that one line on standard error says what is
/// waited for, which process holds it and where the lock is.
const LOCK_SAY_MS: u128 = 2_000;

/// That line. `holder` is the process id the lock's holder wrote down, when it is known.
fn waiting_line(what: &str, holder: Option<&str>, lock: &Path) -> String {
    let who = match holder {
        Some(pid) => format!("process {pid}"),
        None => "a process that has not written its id yet".to_string(),
    };
    format!("kumi: waiting for {what}: {who} holds the lock {}", lock.display())
}

/// How often a held lock is marked as alive, and how old a mark makes it nobody's.
const LOCK_BEAT_MS: u64 = 2_000;
const LOCK_STALE_SECS: u64 = 20;

impl Lock {
    /// Wait for `lock` unless `done` appears first. `None` means someone else did the work.
    fn take_or_done(lock: &Path, done: &Path, what: &str) -> Result<Option<Lock>, String> {
        let started = Instant::now();
        let mut said = false;
        while std::fs::create_dir(lock).is_err() {
            if done.exists() {
                return Ok(None);
            }
            // Waiting is never silent for long: whoever watches a command that prints nothing
            // is told what it waits for, and for whom.
            if !said && started.elapsed().as_millis() >= LOCK_SAY_MS {
                said = true;
                eprintln!("{}", waiting_line(what, Self::holder(lock).as_deref(), lock));
            }
            // Fast path: once `owner` has been written, `held` was already kernel-locked before
            // `owner` existed. If `try_lock()` succeeds here, the OS kernel already released the
            // previous owner's lock (e.g. SIGKILL / crash), so reclaim immediately without waiting
            // out LOCK_STALE_SECS.
            let kernel_dead = lock.join("owner").exists()
                && std::fs::File::options().read(true).write(true).open(lock.join("held")).ok().is_some_and(|f| f.try_lock().is_ok());
            let stale = kernel_dead
                || std::fs::metadata(lock).and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok()).is_none_or(|d| d.as_secs() > LOCK_STALE_SECS);
            if stale {
                // Its holder is gone. Removing it lets one of those waiting create it anew.
                let _ = std::fs::remove_dir_all(lock);
                continue;
            }
            if started.elapsed().as_secs() > 1800 {
                return Err(format!("timed out waiting for another kumi to build {what} (it holds {})", lock.display()));
            }
            std::thread::sleep(std::time::Duration::from_millis(15));
        }
        // Take the kernel lock on `<lock>/held` BEFORE writing `owner` so waiters can safely
        // distinguish an in-flight setup from a dead owner whose kernel lock was released.
        let held = std::fs::File::options().read(true).write(true).create(true).truncate(false).open(lock.join("held")).ok().filter(|f| f.try_lock().is_ok());
        let owner = format!("{} {:016x}", std::process::id(), kumi_rt::run::fresh_seed());
        if let Err(e) = std::fs::write(lock.join("owner"), &owner) {
            // A lock nobody holds is not left behind for the next run to wait out (a full disk).
            drop(held);
            let _ = std::fs::remove_dir_all(lock);
            return Err(format!("{}: {e}", lock.display()));
        }
        let alive = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true));
        let (dir, flag) = (lock.to_path_buf(), alive.clone());
        std::thread::spawn(move || {
            let mut last = Instant::now();
            while flag.load(Ordering::Relaxed) {
                std::thread::sleep(std::time::Duration::from_millis(50));
                if last.elapsed() >= std::time::Duration::from_millis(LOCK_BEAT_MS) && flag.load(Ordering::Relaxed) {
                    last = Instant::now();
                    touch_now(&dir);
                }
            }
        });
        Ok(Some(Lock { dir: lock.to_path_buf(), owner, alive, _held: held }))
    }

    /// The process id its holder wrote into the lock, when it has written one.
    fn holder(lock: &Path) -> Option<String> {
        let owner = std::fs::read_to_string(lock.join("owner")).ok()?;
        owner.split(' ').next().filter(|pid| !pid.is_empty() && pid.bytes().all(|b| b.is_ascii_digit())).map(str::to_string)
    }

    /// True while nobody has taken the lock over. When this is true after some work, the lock
    /// was this process's for the whole of that work.
    fn still_held(&self) -> bool {
        std::fs::read_to_string(self.dir.join("owner")).is_ok_and(|o| o == self.owner)
    }
}

impl Drop for Lock {
    fn drop(&mut self) {
        self.alive.store(false, Ordering::Relaxed);
        if self.still_held() {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }
}

fn touch_now(dir: &Path) {
    let _ = std::fs::File::open(dir).and_then(|f| f.set_modified(std::time::SystemTime::now()));
}

fn touch(dir: &Path) {
    // Mark as used so pruning keeps it, skipping the utimensat syscall if already touched recently.
    let recent = std::fs::metadata(dir).and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok()).is_some_and(|d| d.as_secs() < 300);
    if !recent {
        touch_now(dir);
    }
}

/// The runtime's dependencies (SQLite), built with cargo once per toolchain and profile.
/// This is the only slow step, and it does not repeat when the runtime itself changes.
/// Returns the folder holding the dependency rlibs and its cache key.
/// The profile the runtime's dependencies are built with.
const DEPS_PROFILE: &str = "release";

fn app_uses_fts5(app: &App) -> bool {
    // `schema.sql` is the canonical schema that every migration must produce.
    app.schema.as_bytes().windows(4).any(|w| w.eq_ignore_ascii_case(b"fts5"))
}

/// The flags in `given` (`LIBSQLITE3_FLAGS`) that kumi does not add itself. One that it adds
/// anyway makes no other SQLite, so it must not make another key: cargo sets one of them for
/// everything it runs in this repository (`.cargo/config.toml`).
fn not_ours(given: &str, own: &str) -> String {
    given.split_whitespace().filter(|g| own.split_whitespace().all(|o| o != *g)).collect::<Vec<_>>().join(" ")
}

/// How the runtime's dependencies are built, and the key that follows from it: the manifest,
/// SQLite's compile flags, the key.
#[cfg(test)]
fn deps_recipe(tc: &Toolchain, dep_line: &str) -> (String, String, String) {
    deps_recipe_for(tc, dep_line, false)
}

fn deps_recipe_for(tc: &Toolchain, dep_line: &str, fts5: bool) -> (String, String, String) {
    // One optimized build serves development and release builds alike: SQLite is the slow
    // part, and nothing is gained by compiling it a second time with less optimization.
    let profile = DEPS_PROFILE;
    // SQLite counts its memory use under one process-wide lock unless told not to. With that
    // lock every allocation of every connection queues behind every other: 64 clients reading
    // at once were 12 times slower than they are without it (bench/load/RESULTS.md).
    // Two more, for memory. A statement with RETURNING keeps its rows in a temporary table and
    // writes a statement journal, and SQLite allocates the first 20 pages of every page cache
    // in one piece (87 KB) and the journal's first chunk at 64 KB: two blocks allocated and
    // freed by every such statement. The C library keeps what a thread has once used, so each
    // of a server's threads that ran one write held 150 to 200 KB for good. Pages are now
    // allocated as they are needed, and the journal starts at 16 KB (from there on it goes to
    // a temporary file, where it went from 64 KB before).
    // And each connection sets 48 KB aside when it is opened, for the small blocks of preparing
    // a statement. A server prepares a statement once per connection, so 16 KB do.
    // FTS5 is omitted when an app's schema does not declare an FTS5 virtual table: it shrinks
    // the binary by ~180 KB and avoids pulling `libm.so` (~450 KB RSS) into every server.
    let fts5_flag = if fts5 { "" } else { " -USQLITE_ENABLE_FTS5" };
    let own = format!(
        "-DSQLITE_DEFAULT_MEMSTATUS=0 -DSQLITE_DEFAULT_PCACHE_INITSZ=0 -DSQLITE_DEFAULT_LOOKASIDE=512,32 -DSQLITE_OMIT_LOAD_EXTENSION -DSQLITE_OMIT_DEPRECATED -DSQLITE_OMIT_SHARED_CACHE -DSQLITE_OMIT_TCL_VARIABLE -DSQLITE_OMIT_TRACE -DSQLITE_OMIT_UTF16 -DSQLITE_OMIT_PROGRESS_CALLBACK -DSQLITE_OMIT_COMPLETE -DSQLITE_OMIT_GET_TABLE -DSQLITE_OMIT_AUTHORIZATION -DSQLITE_OMIT_DESERIALIZE -DSQLITE_OMIT_BUILTIN_TEST -DSQLITE_OMIT_COMPILEOPTION_DIAGS -DSQLITE_OMIT_AUTOVACUUM -USQLITE_ENABLE_FTS3 -USQLITE_ENABLE_FTS3_PARENTHESIS{fts5_flag} -USQLITE_ENABLE_RTREE -USQLITE_ENABLE_DBSTAT_VTAB -USQLITE_ENABLE_STAT4 -USQLITE_SOUNDEX -USQLITE_ENABLE_LOAD_EXTENSION -USQLITE_ENABLE_API_ARMOR"
    );
    let sqlite_flags = format!("{} {own}", not_ours(&std::env::var("LIBSQLITE3_FLAGS").unwrap_or_default(), &own));
    // SQLite's C code is compiled at -O2 with per-function/data sections so `--gc-sections`
    // strips unused C code while keeping ~99% of -O3 read/write throughput and low binary size / RSS.
    // The whole recipe is in the key: the manifest the build uses, as it is written below.
    // `libsqlite3-sys` is built from a copy with one line of its manifest changed
    // (`sqlite_source`), so that its bindings are not generated during the build.
    let manifest = format!(
        "[package]\nname = \"kumi-deps\"\nversion = \"0.0.0\"\nedition = \"2024\"\n\n[dependencies]\n{dep_line}\n\n[profile.dev]\nopt-level = 2\ndebug = false\n\n[profile.release]\nopt-level = 3\ncodegen-units = 1\ndebug = false\n\n[profile.release.package.libsqlite3-sys]\nopt-level = \"s\"\n\n[patch.crates-io]\nlibsqlite3-sys = {{ path = \"{SYS_COPY}\" }}\n\n[workspace]\n"
    );
    // Memoize the 181 KB `Cargo.lock` SHA-256 per `(BUILD, tc.vv, dep_line, sqlite_flags)` in the
    // toolchain cache folder so warm check/test runs avoid re-hashing `RT_LOCK` every invocation.
    let memo_id = key_of(&["depskey-v1", BUILD, &tc.vv, profile, &manifest, sqlite_flags.trim()]);
    let memo = cache_dir().join("toolchain").join(format!("dk-{memo_id}"));
    if let Ok(k) = std::fs::read_to_string(&memo)
        && k.len() == 32
        && k.bytes().all(|b| b.is_ascii_hexdigit())
    {
        return (manifest, sqlite_flags, k);
    }
    let key = key_of(&[
        &tc.vv,
        profile,
        &manifest,
        RT_LOCK,
        sqlite_flags.trim(),
        DEPS_PROBE,
        SQLITE_SYS,
        SYS_LINE.0,
        SYS_LINE.1,
        &sys_project().0,
        "embed-bitcode=no,static-sqlite=4,cgu1-deps",
        SQLITE_CFLAGS.unwrap_or_default(),
    ]);
    let _ = std::fs::create_dir_all(cache_dir().join("toolchain"));
    let part = memo.with_extension(format!("{}", std::process::id()));
    if std::fs::write(&part, &key).is_ok() {
        let _ = std::fs::rename(&part, &memo);
    }
    (manifest, sqlite_flags, key)
}

/// What the C compiler is told about SQLite besides its options. Functions and data in sections
/// of their own, so that `--gc-sections` drops the C code an app never reaches. On Linux no
/// unwind tables: a panic never crosses SQLite's frames (a callback catches its own), so the
/// tables served only a debugger, and were 98 KB of every release binary.
const SQLITE_CFLAGS: Option<&str> = if cfg!(target_os = "linux") {
    Some("-ffunction-sections -fdata-sections -fno-asynchronous-unwind-tables -fno-unwind-tables")
} else if cfg!(unix) {
    Some("-ffunction-sections -fdata-sections")
} else {
    None
};

/// Compiler-independent cache key for the compiled C `libsqlite3.a` archive (depends only on
/// host target triple, SQLite source version, optimization level and C flags, so it survives
/// `rustc` upgrades without silently mixing optimization levels).
fn sqlite_c_key(tc: &Toolchain, sqlite_flags: &str) -> String {
    let host = tc.vv.lines().find_map(|l| l.strip_prefix("host: ")).unwrap_or("").trim();
    key_of(&["sqlite3-c-v5", "opt=s", SQLITE_CFLAGS.unwrap_or_default(), host, SQLITE_SYS, sqlite_flags.trim()])
}

/// Find or adopt a prebuilt `libsqlite3.a` directory for `c_key`.
fn find_prebuilt_sqlite(cache: &Path, c_key: &str) -> Option<PathBuf> {
    let dir = cache.join("sqlite").join(c_key);
    if dir.join("ok").exists() && dir.join("libsqlite3.a").is_file() {
        touch(&dir);
        return Some(dir);
    }
    if crate::prebuilt::adopt_sqlite(c_key, &dir) && dir.join("libsqlite3.a").is_file() {
        return Some(dir);
    }
    None
}

/// Save the freshly compiled `libsqlite3.a` from cargo's build-script output into
/// `<cache>/sqlite/<c_key>/libsqlite3.a` so future `rustc` versions and releases can reuse it.
fn save_sqlite_archive(cache: &Path, c_key: &str, build_dir: &Path, from_json: Option<&Path>) {
    let found = from_json.filter(|p| p.is_file()).map(Path::to_path_buf).or_else(|| find_sqlite_archive_in(build_dir));
    let Some(src) = found else { return };
    let dest_dir = cache.join("sqlite").join(c_key);
    if dest_dir.join("ok").exists() {
        return;
    }
    if std::fs::create_dir_all(&dest_dir).is_err() {
        return;
    }
    let part = dest_dir.join(format!("libsqlite3.a.{}", std::process::id()));
    if std::fs::copy(&src, &part).is_ok() && std::fs::rename(&part, dest_dir.join("libsqlite3.a")).is_ok() {
        let _ = std::fs::write(dest_dir.join("ok"), "");
    } else {
        let _ = std::fs::remove_file(&part);
    }
}

/// Find `libsqlite3.a` in either legacy (`build/libsqlite3-sys-<hash>/out/libsqlite3.a`) or
/// Cargo 1.100+ build-unit (`build/libsqlite3-sys/<unit>/out/libsqlite3.a`) layouts.
fn find_sqlite_archive_in(build_dir: &Path) -> Option<PathBuf> {
    let entries = std::fs::read_dir(build_dir).ok()?;
    for entry in entries.flatten() {
        let p = entry.path();
        let Some(name) = p.file_name().map(|n| n.to_string_lossy().into_owned()) else { continue };
        if name != "libsqlite3-sys" && !name.starts_with("libsqlite3-sys-") {
            continue;
        }
        let direct = p.join("out").join("libsqlite3.a");
        if direct.is_file() {
            return Some(direct);
        }
        for sub in std::fs::read_dir(&p).into_iter().flatten().flatten() {
            let nested = sub.path().join("out").join("libsqlite3.a");
            if nested.is_file() {
                return Some(nested);
            }
        }
    }
    None
}

fn is_dep_artifact(path: &Path) -> bool {
    path.is_file() && path.extension().and_then(|e| e.to_str()).is_some_and(|e| matches!(e, "rlib" | "so" | "dylib" | "dll"))
}

fn stage_artifact_file(src: &Path, out: &Path) -> Result<(), String> {
    if src.parent() == Some(out) {
        return Ok(());
    }
    let Some(name) = src.file_name() else { return Ok(()) };
    std::fs::create_dir_all(out).map_err(|e| format!("{}: {e}", out.display()))?;
    let mut dst = out.join(name);
    if dst.exists() {
        // Two distinct build units with the same unhashed filename (e.g. `libfoo.rlib`):
        // disambiguate with a hash of the source path so both stay visible to `rustc -L`.
        let stem = src.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
        let ext = src.extension().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
        let tag = &key_of(&[&src.to_string_lossy()])[..8];
        dst = out.join(format!("{stem}-{tag}.{ext}"));
        if dst.exists() {
            return Ok(());
        }
    }
    if std::fs::hard_link(src, &dst).is_err() {
        std::fs::copy(src, &dst).map_err(|e| format!("{} -> {}: {e}", src.display(), dst.display()))?;
    }
    Ok(())
}

/// Collect compiled dependency artifacts into `out` (`target/<profile>/deps`) from Cargo's
/// `--message-format=json` output, and return `libsqlite3.a` if a build script reported one.
///
/// Cargo <=1.99 writes dependency `.rlib`s directly into `target/<profile>/deps` (so staging is
/// a no-op). Cargo 1.100+ uses a per-unit build layout (`build/<pkg>/<unit>/...`) and may not
/// create `target/<profile>/deps` at all; staging via JSON messages keeps downstream `rustc -L`,
/// prebuilt cache adoption, and fingerprinting identical across all Cargo versions.
fn stage_cargo_artifacts(stdout: &[u8], target_profile: &Path, out: &Path) -> Result<Option<PathBuf>, String> {
    let mut sqlite_archive: Option<PathBuf> = None;
    let mut staged_any = false;
    for line in String::from_utf8_lossy(stdout).lines() {
        let trimmed = line.trim();
        if !trimmed.starts_with('{') {
            continue;
        }
        let Ok(msg) = kumi_rt::json::parse(trimmed) else { continue };
        match msg.text("reason") {
            Some("compiler-artifact") => {
                if let Some(files) = msg.get("filenames") {
                    for item in files.items() {
                        if let Some(p) = item.as_str() {
                            let src = Path::new(p);
                            if is_dep_artifact(src) {
                                stage_artifact_file(src, out)?;
                                staged_any = true;
                            }
                        }
                    }
                }
            }
            Some("build-script-executed") => {
                if sqlite_archive.is_none()
                    && let Some(out_dir) = msg.text("out_dir")
                {
                    let lib = Path::new(out_dir).join("libsqlite3.a");
                    if lib.is_file() {
                        sqlite_archive = Some(lib);
                    }
                }
            }
            _ => {}
        }
    }
    // Fallback if stdout had no JSON (e.g., a wrapper suppressed stdout) and Cargo didn't create `deps/`.
    if !staged_any && !out.is_dir() && target_profile.is_dir() {
        stage_artifacts_walk(target_profile, out)?;
    }
    Ok(sqlite_archive)
}

fn stage_artifacts_walk(dir: &Path, out: &Path) -> Result<(), String> {
    let Ok(entries) = std::fs::read_dir(dir) else { return Ok(()) };
    for entry in entries.flatten() {
        let p = entry.path();
        if p == out {
            continue;
        }
        if p.is_dir() {
            if p.file_name().is_some_and(|n| n == "incremental" || n == ".fingerprint") {
                continue;
            }
            stage_artifacts_walk(&p, out)?;
        } else if is_dep_artifact(&p) {
            stage_artifact_file(&p, out)?;
        }
    }
    Ok(())
}

/// The version of `libsqlite3-sys` that `sqlite_source` knows how to change: the one
/// `Cargo.lock` pins (a test holds the two together).
const SQLITE_SYS: &str = "0.40.0";

/// One line of that crate's manifest, as it is published and as it is built here.
///
/// As published, asking for the hook that reports a row before a write changes it (what a
/// live page's watch keys are made from) also asks for the crate's bindings to be generated
/// during the build. That compiles `bindgen` and the two dozen crates it is made of, runs
/// it, and needs libclang on the machine: a third of the first build, and the only reason a
/// machine needed libclang at all. The bindings the crate ships for the SQLite it bundles
/// already declare the hook's functions (`SYS_HOOK_FNS`, checked before every build), and the
/// crate's build script still compiles SQLite with the hook when the feature is on. So the
/// feature only has to stop asking for generated bindings.
const SYS_LINE: (&str, &str) = ("preupdate_hook = [\"buildtime_bindgen\"]", "preupdate_hook = []");

/// The functions of SQLite that rusqlite calls for that hook. The bindings shipped with the
/// crate must declare every one, or the copy is not used.
const SYS_HOOK_FNS: [&str; 5] =
    ["sqlite3_preupdate_hook", "sqlite3_preupdate_old", "sqlite3_preupdate_new", "sqlite3_preupdate_count", "sqlite3_preupdate_depth"];

/// Where the changed copy of `libsqlite3-sys` is, from the folder of the dependency build.
const SYS_COPY: &str = "sys/vendor/libsqlite3-sys";

/// What `Cargo.lock` pins `libsqlite3-sys` at: version, source, checksum.
fn sys_pin(lock: &str) -> Option<(&str, &str, &str)> {
    let entry = lock.split("[[package]]").find(|e| e.trim_start().starts_with("name = \"libsqlite3-sys\""))?;
    let field = |name: &str| entry.lines().find_map(|l| l.strip_prefix(name)?.strip_prefix(" = \"")?.strip_suffix('"'));
    Some((field("version")?, field("source")?, field("checksum")?))
}

/// The project that fetches `libsqlite3-sys` and nothing else: its manifest and its lock
/// file, which holds the checksum `Cargo.lock` pins, so that cargo takes no other file.
fn sys_project() -> (String, String) {
    let (version, source, checksum) = sys_pin(RT_LOCK).unwrap_or((SQLITE_SYS, "registry+https://github.com/rust-lang/crates.io-index", ""));
    let manifest = format!(
        "[package]\nname = \"kumi-sqlite-source\"\nversion = \"0.0.0\"\nedition = \"2024\"\n\n[dependencies]\nlibsqlite3-sys = {{ version = \"={version}\", default-features = false }}\n\n[workspace]\n"
    );
    let lock = format!(
        "# This file is automatically @generated by Cargo.\n# It is not intended for manual editing.\nversion = 4\n\n[[package]]\nname = \"kumi-sqlite-source\"\nversion = \"0.0.0\"\ndependencies = [\n \"libsqlite3-sys\",\n]\n\n[[package]]\nname = \"libsqlite3-sys\"\nversion = \"{version}\"\nsource = \"{source}\"\nchecksum = \"{checksum}\"\n"
    );
    (manifest, lock)
}

/// Put a copy of `libsqlite3-sys`, as `Cargo.lock` pins it, into `dir/sys/vendor` and change
/// the one line (`SYS_LINE`). Nothing else of the crate is touched: its build script, its
/// copy of SQLite and its shipped bindings are used as they are.
///
/// It refuses, with what to do, when the crate is not what this was written for: another
/// version, a manifest without that line, or shipped bindings without the hook's functions.
fn sqlite_source(dir: &Path, tc: &Toolchain) -> Result<(), String> {
    let sys = dir.join("sys");
    let (manifest, lock) = sys_project();
    std::fs::create_dir_all(sys.join("src")).map_err(|e| e.to_string())?;
    std::fs::write(sys.join("src/lib.rs"), "").map_err(|e| e.to_string())?;
    std::fs::write(sys.join("Cargo.toml"), manifest).map_err(|e| e.to_string())?;
    std::fs::write(sys.join("Cargo.lock"), lock).map_err(|e| e.to_string())?;
    let mut cmd = Command::new(tc.cargo());
    cmd.env("RUSTC", &tc.rustc);
    for name in DEPS_ENV_OFF {
        cmd.env_remove(name);
    }
    no_wrapper_from_a_config_file(&mut cmd);
    let o = cmd.arg("vendor").arg("--locked").arg("--quiet").arg("vendor").current_dir(&sys).output().map_err(|e| format!("cannot run cargo: {e}"))?;
    if !o.status.success() {
        return Err(format!("fetching the source of SQLite (the crate libsqlite3-sys {SQLITE_SYS}) failed:\n{}", String::from_utf8_lossy(&o.stderr)));
    }
    let copy = dir.join(SYS_COPY);
    let not_it = |what: &str| {
        format!(
            "the crate libsqlite3-sys in {} is not what this kumi builds SQLite from: {what}. This kumi was written for libsqlite3-sys {SQLITE_SYS}. \
             Nothing in your app causes this: it is kumi's own check on what it compiles, so update kumi or report it",
            copy.display()
        )
    };
    let text = std::fs::read_to_string(copy.join("Cargo.toml")).map_err(|e| format!("{}: {e}", copy.join("Cargo.toml").display()))?;
    if !text.lines().any(|l| l.trim() == format!("version = \"{SQLITE_SYS}\"")) {
        return Err(not_it("it is another version"));
    }
    if text.lines().filter(|l| l.trim() == SYS_LINE.0).count() != 1 {
        return Err(not_it(&format!("its manifest has no line `{}`", SYS_LINE.0)));
    }
    let bindings = std::fs::read_to_string(copy.join("sqlite3/bindgen_bundled_version.rs")).unwrap_or_default();
    if let Some(missing) = SYS_HOOK_FNS.iter().find(|f| !bindings.contains(&format!("pub fn {f}("))) {
        return Err(not_it(&format!("the bindings it ships do not declare `{missing}`")));
    }
    let changed: String = text.lines().map(|l| if l.trim() == SYS_LINE.0 { SYS_LINE.1 } else { l }).flat_map(|l| [l, "\n"]).collect();
    std::fs::write(copy.join("Cargo.toml"), changed).map_err(|e| e.to_string())?;
    // The list of checksums cargo wrote for the files as they were published.
    let _ = std::fs::remove_file(copy.join(".cargo-checksum.json"));
    Ok(())
}

#[cfg(test)]
fn runtime_deps(cache: &Path, tc: &Toolchain, dep_line: &str) -> Result<(PathBuf, String), String> {
    runtime_deps_for(cache, tc, dep_line, false)
}

/// A held lock means the caller must supply the libraries. Another process
/// can finish the job between the first check and taking the lock.
fn lock_dependencies(dir: &Path) -> Result<Option<Lock>, String> {
    let done = dir.join("ok");
    if done.exists() {
        return Ok(None);
    }
    std::fs::create_dir_all(dir.parent().unwrap()).map_err(|e| e.to_string())?;
    let lock = Lock::take_or_done(&dir.with_extension("lock"), &done, "the runtime's dependencies")?;
    Ok(lock.filter(|_| !done.exists()))
}

fn runtime_deps_for(cache: &Path, tc: &Toolchain, dep_line: &str, fts5: bool) -> Result<(PathBuf, String), String> {
    let profile = DEPS_PROFILE;
    let (manifest, sqlite_flags, key) = deps_recipe_for(tc, dep_line, fts5);
    let mut dir = crate::prebuilt::dependency_dir(cache, &key);
    let mut lock = lock_dependencies(&dir)?;
    if lock.is_some() {
        if crate::prebuilt::adopt(cache, "deps", &key, &dir, &tc.vv) {
            lock = None;
        } else {
            // A damaged or incomplete package may be repaired under the same
            // manifest. Never leave a local build marked good in its slot.
            let local = cache.join("deps").join(&key);
            if dir != local {
                drop(lock);
                dir = local;
                lock = lock_dependencies(&dir)?;
            }
        }
    }
    let out = dir.join("target").join(profile).join("deps");
    let Some(_lock) = lock else {
        touch(&dir);
        return Ok((out, key));
    };
    let c_key = sqlite_c_key(tc, &sqlite_flags);
    let prebuilt_sqlite = find_prebuilt_sqlite(cache, &c_key);
    if prebuilt_sqlite.is_some() {
        eprintln!("kumi: linking prebuilt SQLite for this toolchain (once per toolchain, a few seconds)...");
    } else {
        eprintln!("kumi: building SQLite for this machine (once per toolchain, under a minute)...");
    }
    let built = (|| -> Result<(), String> {
        std::fs::create_dir_all(dir.join("src")).map_err(|e| e.to_string())?;
        sqlite_source(&dir, tc)?;
        let has_dep = |name: &str| dep_line.lines().any(|l| l.trim_start().split([' ', '=']).next() == Some(name));
        let mut lib_rs = String::from("pub use rusqlite;\n");
        for (pkg, krate) in [
            ("mio", "mio"),
            ("signal-hook", "signal_hook"),
            ("ctrlc", "ctrlc"),
            ("rustls", "rustls"),
            ("rustls-pki-types", "rustls_pki_types"),
            ("webpki-roots", "webpki_roots"),
            ("ring", "ring"),
        ] {
            if has_dep(pkg) {
                lib_rs.push_str(&format!("pub use {krate};\n"));
            }
        }
        std::fs::write(dir.join("src/lib.rs"), lib_rs).map_err(|e| e.to_string())?;
        let use_manifest = match &prebuilt_sqlite {
            Some(_) => {
                // Swap `bundled` for `modern_sqlite` + `bundled_bindings` so cargo links the
                // precompiled `libsqlite3.a` directly without invoking the C compiler.
                let rusqlite_line = dep_line.lines().find(|l| l.trim_start().starts_with("rusqlite")).unwrap_or(dep_line);
                let swapped = rusqlite_line.replace("\"bundled\"", "\"modern_sqlite\"");
                manifest.replace(
                    rusqlite_line,
                    &format!("{swapped}\nlibsqlite3-sys = {{ version = \"={SQLITE_SYS}\", default-features = false, features = [\"bundled_bindings\", \"preupdate_hook\"] }}"),
                )
            }
            None => manifest.clone(),
        };
        std::fs::write(dir.join("Cargo.toml"), &use_manifest).map_err(|e| e.to_string())?;
        std::fs::write(dir.join("Cargo.lock"), RT_LOCK).map_err(|e| e.to_string())?;
        // cargo picks a compiler by its own rules (the folder it runs in, which is this one in
        // the cache and not the app's; its configuration; the environment). It is told which
        // one: the compiler the key above names, which also compiles the runtime and the
        // shards. And nothing from the environment that the key does not hold may change what
        // is built.
        let mut cmd = Command::new(tc.cargo());
        cmd.env("RUSTC", &tc.rustc);
        for name in DEPS_ENV_OFF {
            cmd.env_remove(name);
        }
        no_wrapper_from_a_config_file(&mut cmd);
        // Native machine code only (no LLVM bitcode): release builds pre-optimize the runtime
        // once with `codegen-units=1` so app builds link fast without per-app LTO.
        cmd.env("CARGO_ENCODED_RUSTFLAGS", "-C\x1fembed-bitcode=no");
        cmd.arg("build")
            .arg("--lib")
            .arg("--quiet")
            .arg("--message-format=json")
            .current_dir(&dir)
            .env("CARGO_TARGET_DIR", dir.join("target"))
            .env("CARGO_BUILD_BUILD_DIR", dir.join("target"));
        if let Some(sq_dir) = &prebuilt_sqlite {
            // Force libsqlite3-sys off system pkg-config so it links our static `libsqlite3.a`
            // from `sq_dir` rather than a dynamic system `/usr/lib/libsqlite3.so`.
            cmd.env("SQLITE3_LIB_DIR", sq_dir).env("SQLITE3_STATIC", "1").env("PKG_CONFIG", "/nonexistent-pkg-config");
        } else {
            cmd.env("LIBSQLITE3_FLAGS", sqlite_flags.trim());
            if let Some(flags) = SQLITE_CFLAGS {
                cmd.env("CFLAGS", flags);
            }
        }
        cmd.arg("--release");
        let o = cmd.output().map_err(|e| format!("cannot run cargo: {e}"))?;
        if !o.status.success() {
            return Err(format!("building the runtime's dependencies failed:\n{}", String::from_utf8_lossy(&o.stderr)));
        }
        let target_profile = dir.join("target").join(profile);
        let sqlite_from_json = stage_cargo_artifacts(&o.stdout, &target_profile, &out)?;
        if prebuilt_sqlite.is_none() {
            save_sqlite_archive(cache, &c_key, &target_profile.join("build"), sqlite_from_json.as_deref());
        }
        // What was built is believed once the compiler of this run has used it: a library
        // made by another compiler, or one that is not where it is expected, fails here, once,
        // and not in every later run with a cache entry that says all is well.
        let rusqlite = rusqlite_in(&out)?;
        std::fs::write(dir.join("probe.rs"), DEPS_PROBE).map_err(|e| e.to_string())?;
        let mut probe = Command::new(&tc.rustc);
        probe.arg("--edition=2024").arg("--crate-name").arg("kumi_deps_probe").arg("--crate-type=rlib").arg("--emit=metadata");
        probe.arg("--extern").arg(format!("rusqlite={}", rusqlite.display())).arg("-L").arg(format!("dependency={}", out.display()));
        probe.arg("--cap-lints=allow").arg("-o").arg(dir.join("probe.rmeta")).arg(dir.join("probe.rs"));
        let o = probe.current_dir(&dir).output().map_err(|e| format!("cannot run rustc: {e}"))?;
        if !o.status.success() {
            return Err(format!("the runtime's dependencies were built, but {} cannot use them:\n{}", tc.rustc.display(), String::from_utf8_lossy(&o.stderr)));
        }
        // The bindings were not generated: nothing of `bindgen` was compiled. Were it
        // otherwise, the copy would not have been what was built, and the key would lie.
        if std::fs::read_dir(&out).map_err(|e| e.to_string())?.flatten().any(|e| e.file_name().to_string_lossy().starts_with("libbindgen-")) {
            return Err(format!("the runtime's dependencies were built with generated bindings, not from the copy in {}", dir.join(SYS_COPY).display()));
        }
        // Only the rlibs are needed from here on, and of the copy what says what it is: its
        // manifest and its Rust sources, without the ten megabytes of C.
        for big in ["sqlite3/sqlite3.c", "sqlcipher"] {
            let big = dir.join(SYS_COPY).join(big);
            let _ = if big.is_dir() { std::fs::remove_dir_all(&big) } else { std::fs::remove_file(&big) };
        }
        for scratch in ["build", "build-unit", "incremental", ".fingerprint"] {
            let _ = std::fs::remove_dir_all(target_profile.join(scratch));
        }
        Ok(())
    })();
    match built {
        Ok(()) => std::fs::write(dir.join("ok"), "").map_err(|e| e.to_string())?,
        Err(e) => {
            // Nothing of a build that failed is kept: the next run starts it over.
            let _ = std::fs::remove_dir_all(&dir);
            return Err(e);
        }
    }
    Ok((out, key))
}

/// What the compiler of a run is given to prove that it can use the dependencies cargo built.
const DEPS_PROBE: &str = "pub fn probe() -> &'static str {\n    rusqlite::version()\n}\n";

/// Settings of cargo that change which compiler runs, with what flags, or where the result
/// lands. The key of the dependencies holds none of them, so none of them may apply.
const DEPS_ENV_OFF: [&str; 11] = [
    "RUSTFLAGS",
    "CARGO_ENCODED_RUSTFLAGS",
    "CARGO_BUILD_RUSTFLAGS",
    "CARGO_BUILD_RUSTC",
    "CARGO_BUILD_TARGET",
    "CARGO_BUILD_TARGET_DIR",
    "CARGO_BUILD_BUILD_DIR",
    "RUSTC_WRAPPER",
    "CARGO_BUILD_RUSTC_WRAPPER",
    "RUSTC_WORKSPACE_WRAPPER",
    "CARGO_BUILD_RUSTC_WORKSPACE_WRAPPER",
];

/// Taking a wrapper out of the environment is not enough: cargo then takes the one a
/// configuration file names (`build.rustc-wrapper` in `~/.cargo/config.toml`, a compile
/// cache such as sccache), and the dependencies would be built by something their key does
/// not hold, or not at all where that wrapper cannot run. An empty `RUSTC_WRAPPER` is cargo's
/// own way of saying "none, whatever a file says".
fn no_wrapper_from_a_config_file(cmd: &mut Command) {
    cmd.env("RUSTC_WRAPPER", "").env("RUSTC_WORKSPACE_WRAPPER", "");
}

/// The rlib for `crate_name` among the dependencies in `deps`.
fn crate_rlib_in(deps: &Path, crate_name: &str) -> Result<PathBuf, String> {
    let prefix = format!("lib{crate_name}-");
    let exact = format!("lib{crate_name}.rlib");
    std::fs::read_dir(deps)
        .map_err(|e| format!("{}: {e}", deps.display()))?
        .flatten()
        .map(|e| e.path())
        .find(|p| {
            p.file_name().is_some_and(|n| {
                let s = n.to_string_lossy();
                (s.starts_with(&prefix) && p.extension().is_some_and(|x| x == "rlib")) || s == exact
            })
        })
        .ok_or_else(|| format!("no {crate_name} library in {}", deps.display()))
}

/// The rusqlite library among the dependencies in `deps`.
fn rusqlite_in(deps: &Path) -> Result<PathBuf, String> {
    crate_rlib_in(deps, "rusqlite")
}

/// The crate the runtime hears of `SIGTERM` through, on this system (`kumi-rt/Cargo.toml`).
const SIGNALS: &str = if cfg!(unix) { "signal_hook" } else { "ctrlc" };

/// All `[dependencies]` lines declared in `kumi-rt/Cargo.toml`, with those for this system.
fn rt_dep_lines() -> Result<String, String> {
    let mut in_deps = false;
    let mut lines = Vec::new();
    for line in RT_MANIFEST.lines() {
        let t = line.trim();
        if t.starts_with('[') {
            in_deps = t == "[dependencies]" || t == if cfg!(unix) { "[target.'cfg(unix)'.dependencies]" } else { "[target.'cfg(not(unix))'.dependencies]" };
            continue;
        }
        if in_deps && !t.is_empty() && !t.starts_with('#') {
            lines.push(t);
        }
    }
    if !lines.iter().any(|l| l.starts_with("rusqlite")) {
        return Err("runtime manifest has no rusqlite line".into());
    }
    Ok(lines.join("\n"))
}

/// A checksum of the runtime's sources as this CLI carries them. Working it out reads 600 KB
/// on every run (3 ms, half of a run in which nothing changed), and it is the same for every
/// run of one build of the CLI: so it is worked out once per build and kept next to the cache,
/// under the build's own fingerprint, which already covers these sources.
fn runtime_sources_sum(cache: &Path) -> String {
    let memo = cache.join("toolchain").join(format!("rt-{BUILD}"));
    if let Ok(sum) = std::fs::read_to_string(&memo)
        && sum.len() == 64
        && sum.bytes().all(|b| b.is_ascii_hexdigit())
    {
        return sum;
    }
    let mut h = checksum::Sha256::default();
    for (name, source) in RT_SRC {
        for part in [name, source] {
            h.update(&(part.len() as u64).to_le_bytes());
            h.update(part.as_bytes());
        }
    }
    let sum = sha::hex(&h.finish());
    let _ = std::fs::create_dir_all(cache.join("toolchain"));
    let part = memo.with_extension(format!("{}", std::process::id()));
    if std::fs::write(&part, &sum).is_ok() {
        let _ = std::fs::rename(&part, &memo);
    }
    sum
}

fn rt_lib_name(dylib: bool) -> &'static str {
    if !dylib {
        "libkumi_rt.rlib"
    } else if cfg!(target_vendor = "apple") {
        "libkumi_rt.dylib"
    } else {
        "libkumi_rt.so"
    }
}

/// The dependency crates hashed into `<deps_root>/deps.fp` (shared with `prebuilt::adopt` so
/// precomputed fingerprints never drift from `deps_fingerprint`).
pub(crate) const DEPS_FP_CRATES: [&str; 7] = ["rusqlite", "mio", SIGNALS, "rustls", "rustls_pki_types", "webpki_roots", "ring"];

/// Content fingerprint of the compiled dependency `.rlib`s in `deps` (cached in
/// `<deps_root>/deps.fp`). Two builds of the same `deps_key` in different folders embed
/// different Cargo crate SVHs in their `.rlib`s; folding the compiled `.rlib` bytes into
/// `rt_key` guarantees a prebuilt `libkumi_rt.rlib` is never paired with an SVH-mismatched
/// local `deps` directory (which would otherwise fail with `rustc` E0463).
fn deps_fingerprint(deps: &Path) -> String {
    let memo = deps.parent().and_then(|p| p.parent()).and_then(|p| p.parent()).map(|d| d.join("deps.fp"));
    if let Some(ref m) = memo
        && let Ok(fp) = std::fs::read_to_string(m)
        && fp.len() == 32
        && fp.bytes().all(|b| b.is_ascii_hexdigit())
    {
        return fp;
    }
    let mut h = checksum::Sha256::default();
    let mut found = false;
    for name in DEPS_FP_CRATES {
        if let Ok(path) = crate_rlib_in(deps, name)
            && let Ok(bytes) = std::fs::read(&path)
        {
            found = true;
            h.update(name.as_bytes());
            h.update(&(bytes.len() as u64).to_le_bytes());
            h.update(&bytes);
        }
    }
    if !found {
        return String::new();
    }
    let fp = sha::hex(&h.finish())[..32].to_string();
    if let Some(m) = memo {
        let part = m.with_extension(format!("{}", std::process::id()));
        if std::fs::write(&part, &fp).is_ok() {
            let _ = std::fs::rename(&part, &m);
        }
    }
    fp
}

/// How the runtime is compiled, as `rustc` is told in `runtime`, and the key that follows.
fn rt_recipe(release: bool, dylib: bool, deps_key: &str, deps_fp: &str) -> ([&'static str; 6], String) {
    let flags = [
        "--edition=2024",
        if dylib { "--crate-type=dylib" } else { "--crate-type=rlib" },
        if release {
            "opt-level=3"
        } else if dylib {
            "opt-level=0"
        } else {
            "opt-level=1"
        },
        "debuginfo=0",
        "overflow-checks=on",
        "--cap-lints=warn",
    ];
    let mode = match (release, dylib) {
        (true, _) => "release-cgu1-split-cold-v2",
        (false, true) => "dev-dylib-no-debug-assert",
        (false, false) => "dev",
    };
    let key = key_of(&[deps_key, deps_fp, mode, &flags.join(" "), &runtime_sources_sum(&cache_dir())]);
    (flags, key)
}

/// Build the runtime for this toolchain and profile: one `rustc` call against the prebuilt
/// dependencies, stored under a hash of the runtime's sources.
fn runtime(release: bool, dylib: bool, fts5: bool, tc: &Toolchain, report: &mut Report) -> Result<Rt, String> {
    let dep_line = rt_dep_lines()?;
    let (deps, deps_key) = runtime_deps_for(&cache_dir(), tc, &dep_line, fts5)?;
    let deps_fp = deps_fingerprint(&deps);
    let sysroot_lib = tc.sysroot_lib();
    let dylib = dylib && !release && cfg!(unix) && sysroot_lib.is_some();
    // How the runtime is compiled, as `rustc` is told below.
    let (flags, key) = rt_recipe(release, dylib, &deps_key, &deps_fp);
    let dir = cache_dir().join("rt").join(&key);
    let cold_rlib = release.then(|| dir.join("libkumi_rt_cold.rlib"));
    let rt = Rt {
        rlib: dir.join(rt_lib_name(dylib)),
        cold_rlib,
        deps,
        key,
        rustc: tc.rustc.clone(),
        linker: tc.linker.clone(),
        release_linker: tc.release_linker.clone(),
        dylib,
        sysroot_lib,
    };
    if dir.join("ok").exists() {
        touch(&dir);
        return Ok(rt);
    }
    std::fs::create_dir_all(dir.parent().unwrap()).map_err(|e| e.to_string())?;
    let Some(_lock) = Lock::take_or_done(&dir.with_extension("lock"), &dir.join("ok"), "the runtime")? else {
        return Ok(rt);
    };
    let result = (|| -> Result<(), String> {
        if dir.join("ok").exists() || crate::prebuilt::adopt(&cache_dir(), "rt", &rt.key, &dir, &tc.vv) {
            return Ok(());
        }
        for (n, s) in RT_SRC {
            let path = dir.join(n);
            std::fs::create_dir_all(path.parent().unwrap()).map_err(|e| e.to_string())?;
            std::fs::write(path, s).map_err(|e| e.to_string())?;
        }
        let rusqlite = rusqlite_in(&rt.deps)?;
        let mio = crate_rlib_in(&rt.deps, "mio")?;
        let signals = crate_rlib_in(&rt.deps, SIGNALS)?;
        let rustls = crate_rlib_in(&rt.deps, "rustls")?;
        let rustls_pki_types = crate_rlib_in(&rt.deps, "rustls_pki_types")?;
        let webpki_roots = crate_rlib_in(&rt.deps, "webpki_roots")?;
        let ring = crate_rlib_in(&rt.deps, "ring")?;
        let mut cmd = Command::new(&tc.rustc);
        cmd.arg(flags[0]).arg("--crate-name").arg("kumi_rt").arg(flags[1]).arg(dir.join("src/lib.rs"));
        cmd.arg("--extern")
            .arg(format!("rusqlite={}", rusqlite.display()))
            .arg("--extern")
            .arg(format!("mio={}", mio.display()))
            .arg("--extern")
            .arg(format!("{SIGNALS}={}", signals.display()))
            .arg("--extern")
            .arg(format!("rustls={}", rustls.display()))
            .arg("--extern")
            .arg(format!("rustls_pki_types={}", rustls_pki_types.display()))
            .arg("--extern")
            .arg(format!("webpki_roots={}", webpki_roots.display()))
            .arg("--extern")
            .arg(format!("ring={}", ring.display()))
            .arg("-L")
            .arg(format!("dependency={}", rt.deps.display()));
        cmd.arg("-C").arg(flags[2]).arg("-C").arg(flags[3]).arg("-C").arg(flags[4]);
        if release {
            // Whole-crate optimization of the hot runtime once at prebuild time (no per-app LTO):
            // excludes the test harness (`kumi_release`) and splits cold `dash`+`setup` into a
            // companion size-optimized rlib (`kumi_split_cold`).
            cmd.arg("--cfg").arg("kumi_release").arg("--cfg").arg("kumi_split_cold");
            cmd.arg("-C").arg("codegen-units=1").arg("-C").arg("embed-bitcode=no");
        } else if dylib {
            // This library only serves checks and tests. Preserve the assertion and
            // overflow behavior of the optimized runtime without running its optimizer.
            cmd.args(["-C", "debug-assertions=off", "-C", "prefer-dynamic", "-C", "embed-bitcode=no"]);
            if cfg!(target_vendor = "apple") {
                cmd.arg("-C").arg("link-arg=-Wl,-install_name,@rpath/libkumi_rt.dylib");
            }
        } else {
            cmd.arg("-C").arg("embed-bitcode=no");
        }
        cmd.arg(format!("--remap-path-prefix={}=kumi-rt", dir.display())).arg(flags[5]).arg("--out-dir").arg(&dir);
        let o = cmd.output().map_err(|e| format!("cannot run rustc: {e}"))?;
        if !o.status.success() {
            return Err(format!("building the runtime failed:\n{}", String::from_utf8_lossy(&o.stderr)));
        }
        if !rt.rlib.is_file() {
            return Err(format!("building the runtime left no {}", rt.rlib.display()));
        }
        if let Some(cold_out) = &rt.cold_rlib {
            let cold_dir = dir.join("cold");
            std::fs::create_dir_all(cold_dir.join("dash")).map_err(|e| e.to_string())?;
            std::fs::write(cold_dir.join("lib.rs"), "#![forbid(unsafe_code)]\npub mod dash;\npub mod replay_run;\npub mod setup;\n")
                .map_err(|e| e.to_string())?;
            for (n, s) in RT_SRC {
                if *n == "src/dash.rs" || n.starts_with("src/dash/") || *n == "src/setup.rs" || *n == "src/replay_run.rs" {
                    let rel = n.strip_prefix("src/").unwrap_or(n);
                    let dest = cold_dir.join(rel);
                    if let Some(parent) = dest.parent() {
                        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
                    }
                    let rewritten = s.replace("crate::", "kumi_rt::").replace("kumi_rt::replay_run", "crate::replay_run");
                    std::fs::write(dest, rewritten).map_err(|e| e.to_string())?;
                }
            }
            let mut cold = Command::new(&tc.rustc);
            cold.arg("--edition=2024")
                .arg("--crate-name")
                .arg("kumi_rt_cold")
                .arg("--crate-type=rlib")
                .arg(cold_dir.join("lib.rs"))
                .arg("--extern")
                .arg(format!("kumi_rt={}", rt.rlib.display()))
                .arg("-L")
                .arg(format!("dependency={}", rt.deps.display()))
                .arg("-C")
                .arg("opt-level=s")
                .arg("-C")
                .arg("codegen-units=1")
                .arg("-C")
                .arg("debuginfo=0")
                .arg("-C")
                .arg("overflow-checks=on")
                .arg("-C")
                .arg("embed-bitcode=no")
                .arg(format!("--remap-path-prefix={}=kumi-rt-cold", cold_dir.display()))
                .arg("--cap-lints=allow")
                .arg("-o")
                .arg(cold_out);
            let o = cold.output().map_err(|e| format!("cannot run rustc: {e}"))?;
            if !o.status.success() {
                return Err(format!("building the runtime cold library failed:\n{}", String::from_utf8_lossy(&o.stderr)));
            }
            if !cold_out.is_file() {
                return Err(format!("building the runtime left no {}", cold_out.display()));
            }
        }
        std::fs::write(dir.join("ok"), "").map_err(|e| e.to_string())?;
        Ok(())
    })();
    result?;
    report.rt_built = true;
    Ok(rt)
}

struct Unit {
    name: String,
    /// Where the generated source is kept in the checkout, for people to read. The compiler
    /// is never given this file.
    src: PathBuf,
    /// The generated source, as this run generated it.
    code: String,
    /// `code_sum` of `code`: what the key holds of it.
    sum: String,
    /// The files the generated source includes, each with its content as this run read it,
    /// once: script bodies (as the spec checks saw them) and static files.
    files: Vec<(PathBuf, Vec<u8>)>,
    externs: Vec<(String, PathBuf)>,
    /// Keys of the units this one links against.
    dep_keys: String,
}

struct Built {
    dir: PathBuf,
    cached: bool,
}

/// The key an artifact is stored under: everything that decides it. What is hashed here is
/// held in memory, and `compile_locked` hands the compiler exactly these bytes (`snapshot`),
/// so an artifact cannot be stored under the key of other code than it was made from,
/// whatever happens to the files in the checkout while the build runs.
fn unit_key(unit: &Unit, kind: &str, rt: &Rt, root: &Path, release: bool) -> String {
    unit_key_of(BUILD, unit, kind, rt, root, release)
}

/// What a release build is told so that its binary carries no symbols it does not need.
///
/// Everywhere but on Apple's systems that is the compiler's own `strip=symbols`, which the
/// linker carries out. On macOS the compiler does it after linking, with a tool from its
/// toolchain (`rust-objcopy`), and that tool does not run in every install: one that cannot
/// load its LLVM library fails, the compiler warns, and the binary is left as it was. Two
/// Macs with the same sources would then build different binaries, and a release manifest
/// records the binary's hash. There the linker is asked instead, which every build has:
/// `-x` leaves out the symbols that are not global and `-S` the debugging entries, which is
/// what `strip=symbols` comes to on that system. One way per system, never a fallback that
/// depends on what happens to be installed.
fn strip_args(apple: bool) -> &'static [&'static str] {
    if apple { &["-C", "link-arg=-Wl,-x", "-C", "link-arg=-Wl,-S"] } else { &["-C", "strip=symbols"] }
}

/// The linker a unit of this kind is linked with, when it is not the compiler's default: a
/// fast one for development and test binaries, and `release_linker` for release binaries.
fn linker_of<'a>(kind: &str, rt: &'a Rt, release: bool) -> Option<&'a Linker> {
    if release { rt.release_linker.as_ref().filter(|_| kind == "main") } else { rt.linker.as_ref().filter(|_| matches!(kind, "test" | "stest" | "main")) }
}

/// A checksum of a generated source, the same wherever the app is checked out: the path of
/// the app folder is read as `$ROOT`.
fn code_sum(code: &str, root: &Path) -> String {
    let root_s = root.to_string_lossy();
    sha::hex(&checksum::sha256(code.replace(root_s.as_ref(), "$ROOT").as_bytes()))
}

/// What the last line of a generated source in `.kumi/gen` begins with. The line ends with
/// the source's checksum; the word before it says which build of the CLI worked it out, for
/// which app folder.
fn sum_line_start(build: &str, root: &Path) -> String {
    format!("// kumi: checksum of the lines above, by {}: ", key_of(&[build, &root.to_string_lossy()]))
}

/// Keep the generated source `code` in the checkout at `path`, for people to read, and return
/// its checksum (`code_sum`).
///
/// A shard's generated source is some 18 KB per script, and a checksum of it is part of the
/// shard's key, on every run, for every shard: hashing those bytes was most of what a run in
/// which nothing changed spent in the driver. So the file ends with a line that holds the
/// checksum, and a run that finds its own source there, byte for byte, followed by that line
/// from the same build of the CLI for the same folder, takes the checksum from the line. The
/// comparison is of every byte, so the checksum that is believed is one a run worked out
/// from these very bytes. The file is replaced whole (written beside its place and moved
/// there), so the line under a source is always the one that was written with it.
fn keep_source(path: &Path, code: &str, root: &Path, build: &str) -> Result<String, String> {
    let start = sum_line_start(build, root);
    if let Ok(old) = std::fs::read(path) {
        let kept = old.strip_prefix(code.as_bytes()).and_then(|rest| rest.strip_prefix(start.as_bytes())).and_then(|rest| rest.strip_suffix(b"\n"));
        if let Some(sum) = kept.filter(|sum| sum.len() == 64 && sum.iter().all(|b| b.is_ascii_hexdigit())) {
            return Ok(String::from_utf8_lossy(sum).into_owned());
        }
    }
    let sum = code_sum(code, root);
    let part = path.with_extension(format!("{}.part", std::process::id()));
    let written = std::fs::write(&part, format!("{code}{start}{sum}\n")).and_then(|()| std::fs::rename(&part, path));
    if let Err(e) = written {
        let _ = std::fs::remove_file(&part);
        return Err(format!("{}: {e}", path.display()));
    }
    Ok(sum)
}

/// `unit_key` for a CLI with the fingerprint `build`.
fn unit_key_of(build: &str, unit: &Unit, kind: &str, rt: &Rt, root: &Path, release: bool) -> String {
    let profile = if release { "release" } else { "dev" };
    let mut h = checksum::Sha256::default();
    let mut part = |p: &[u8]| {
        h.update(&(p.len() as u64).to_le_bytes());
        h.update(p);
    };
    let linker = linker_of(kind, rt, release).map_or("", |l| l.id.as_str());
    for p in [build, kind, profile, rt.key.as_str(), linker, unit.name.as_str(), unit.sum.as_str(), unit.dep_keys.as_str()] {
        part(p.as_bytes());
    }
    for (path, bytes) in &unit.files {
        part(path.strip_prefix(root).unwrap_or(path).to_string_lossy().as_bytes());
        part(bytes);
    }
    sha::hex(&h.finish())[..32].to_string()
}

fn compile(unit: &Unit, kind: &str, rt: &Rt, root: &Path, release: bool, fresh: bool) -> Result<Built, String> {
    compile_keyed_cgu(unit, &unit_key(unit, kind, rt, root, release), kind, rt, root, release, fresh, None)
}

/// `compile` for a unit whose key (`unit_key`) the caller has worked out already.
fn compile_keyed(unit: &Unit, key: &str, kind: &str, rt: &Rt, root: &Path, release: bool, fresh: bool) -> Result<Built, String> {
    compile_keyed_cgu(unit, key, kind, rt, root, release, fresh, None)
}

#[allow(clippy::too_many_arguments)]
fn compile_keyed_cgu(
    unit: &Unit,
    key: &str,
    kind: &str,
    rt: &Rt,
    root: &Path,
    release: bool,
    fresh: bool,
    cgu_override: Option<usize>,
) -> Result<Built, String> {
    let dir = cache_dir().join("art").join(key);
    if dir.join("ok").exists() && !fresh {
        touch(&dir);
        return Ok(Built { dir, cached: true });
    }
    // One process builds a given artifact; others asking for the same one wait for it.
    let art = cache_dir().join("art");
    std::fs::create_dir_all(&art).map_err(|e| e.to_string())?;
    // With `--fresh` the artifact is built again whether or not it is there.
    let done = if fresh { art.join(format!("{key}.never")) } else { dir.join("ok") };
    let Some(_lock) = Lock::take_or_done(&art.join(format!("{key}.lock")), &done, &format!("`{}`", unit.name))? else {
        return Ok(Built { dir, cached: true });
    };
    if dir.join("ok").exists() && !fresh {
        return Ok(Built { dir, cached: true });
    }
    // The copy the compiler reads has a fixed place in the checkout: its path is among the
    // compiler's arguments, and the compiler's own incremental state (kept per checkout) is
    // thrown away when those change. One build at a time uses that place.
    let snap = root.join(".kumi").join("snap").join(kind).join(&unit.name);
    std::fs::create_dir_all(snap.parent().unwrap_or(root)).map_err(|e| e.to_string())?;
    let never = snap.with_extension("never");
    let Some(place) = Lock::take_or_done(&snap.with_extension("lock"), &never, &format!("`{}` in this checkout", unit.name))? else {
        return Err(format!("{} is in the way: remove it", never.display()));
    };
    let busy = Busy::take(&snap.with_extension("busy"), &unit.name)?;
    compile_locked(unit, kind, rt, root, release, &dir, key, &snap, &place, busy.as_ref(), cgu_override)
}

/// A lock that a compiler and every process it starts hold for as long as any of them lives.
///
/// The place a unit is compiled in (the copy the compiler reads, the folder it writes to) is
/// guarded between kumi processes by `Lock`, which gives a place up for dead when its holder
/// shows no sign of life. But a compiler outlives an kumi that was killed, and the linker
/// it started outlives a compiler that was killed, and they go on writing to that place.
/// This lock is the kernel's: it is taken on an open file, and the compiler is started with
/// that file open under a number of its own (`BUSY_FD`), which every process started from
/// there on inherits. So the lock is held until kumi, the compiler, the linker and whatever
/// else was started have all let go of the file, which for a process that dies is when it
/// dies. Whoever compiles in the place next waits here for all of them. No process ids, no
/// timing.
struct Busy(std::fs::File);

/// The descriptor the locked file is handed down under. Not 0, 1 or 2: a program gives its
/// children other files in those places (the compiler starts the linker with nothing as its
/// standard input).
const BUSY_FD: u32 = 9;

impl Busy {
    /// `None` where this cannot be done (no such locks on the file system, no shell to hand
    /// the file down with): then the compiler is given a folder of this process's own to
    /// write to, as slow as that is (see `compile_locked`).
    fn take(file: &Path, what: &str) -> Result<Option<Busy>, String> {
        if !cfg!(unix) || !is_program(Path::new("/bin/sh")) {
            return Ok(None);
        }
        let Ok(f) = std::fs::File::options().read(true).write(true).create(true).truncate(false).open(file) else { return Ok(None) };
        let started = Instant::now();
        let mut said = false;
        loop {
            match f.try_lock() {
                Ok(()) => {
                    // For whoever waits next: who took it. A compiler or linker this process
                    // starts may hold it after this process is gone.
                    use std::io::Write as _;
                    let _ = f.set_len(0);
                    let _ = (&f).write_all(std::process::id().to_string().as_bytes());
                    return Ok(Some(Busy(f)));
                }
                Err(std::fs::TryLockError::WouldBlock) => {}
                Err(std::fs::TryLockError::Error(_)) => return Ok(None),
            }
            if started.elapsed().as_secs() > 1800 {
                return Err(format!(
                    "timed out waiting for an earlier compilation of `{what}` in this checkout to end (a process still holds {})\n  fix: look for a `rustc` left running by an kumi that was stopped, and end it",
                    file.display()
                ));
            }
            if !said && started.elapsed().as_millis() >= LOCK_SAY_MS {
                said = true;
                let holder = std::fs::read_to_string(file)
                    .ok()
                    .map(|pid| pid.trim().to_string())
                    .filter(|pid| !pid.is_empty() && pid.bytes().all(|b| b.is_ascii_digit()));
                let line = waiting_line(&format!("an earlier compilation of `{what}` in this checkout to end"), holder.as_deref(), file);
                eprintln!("{line} (or a compiler or linker that process started)");
            }
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
    }

    /// The command that runs `program` holding this lock, it and everything it starts: a
    /// shell that opens the locked file (its standard input) under `BUSY_FD` and then becomes
    /// `program`. The arguments of `program` are added to what is returned.
    fn command(&self, program: &Path) -> std::io::Result<Command> {
        let mut cmd = Command::new("/bin/sh");
        cmd.arg("-c").arg(format!("exec {BUSY_FD}<&0 && exec \"$0\" \"$@\"")).arg(program).stdin(self.0.try_clone()?);
        Ok(cmd)
    }
}

/// Write what was hashed into `snap`, a folder nothing but the holder of its lock writes to,
/// and return the source file to compile: the generated source with every `include!` pointing
/// at the copy next to it. The compiler then reads nothing from the scripts in the checkout,
/// so a file saved there while the build runs cannot end up in an artifact whose key says
/// otherwise.
fn snapshot(unit: &Unit, root: &Path, snap: &Path) -> Result<PathBuf, String> {
    let internal = |what: String| format!("kumi: {what}. This is a fault in kumi, not in the app: please report it.");
    let _ = std::fs::remove_dir_all(snap);
    let inside = |p: &Path| p.strip_prefix(root).map(|rel| snap.join(rel)).map_err(|_| internal(format!("{} is not inside the app folder", p.display())));
    let put = |to: &Path, bytes: &[u8]| -> Result<(), String> {
        std::fs::create_dir_all(to.parent().unwrap_or(snap)).and_then(|()| std::fs::write(to, bytes)).map_err(|e| format!("{}: {e}", to.display()))
    };
    // Paths are written into the generated source as Rust string literals.
    let lit = |p: &Path| format!("{:?}", p.to_string_lossy());
    let mut copies: std::collections::HashMap<String, (String, usize)> = std::collections::HashMap::new();
    for (path, bytes) in &unit.files {
        let to = inside(path)?;
        put(&to, bytes)?;
        copies.insert(lit(path), (lit(&to), 0));
    }
    // One pass over the source: every include of a file in the app folder is pointed at its
    // copy. One that names a file which was not hashed is refused: the compiler would read
    // the checkout. (The copy itself lies under the app folder; the source never names it.)
    let live = lit(&root.join("x"));
    let live = &live[..live.len() - 2];
    let mut code = String::with_capacity(unit.code.len() + unit.files.len() * 64);
    let mut rest = unit.code.as_str();
    while let Some(at) = rest.find(live) {
        let (before, from) = rest.split_at(at);
        code.push_str(before);
        let included = ["include!(", "include_bytes!(", "include_str!("].iter().any(|mac| before.ends_with(mac));
        // The literal ends at its closing quote; a path holds no line break, and an escaped quote is passed over.
        let mut escaped = false;
        let closing = from.char_indices().skip(1).find(|(_, c)| {
            let closes = *c == '"' && !escaped;
            escaped = *c == '\\' && !escaped;
            closes
        });
        let end = closing.map_or(from.len(), |(i, _)| i + 1);
        let literal = &from[..end];
        match (included, copies.get_mut(literal)) {
            (true, Some((copy, seen))) => {
                *seen += 1;
                code.push_str(copy);
            }
            (true, None) => {
                return Err(internal(format!("the generated source of `{}` includes {literal} from the app folder, which is not among its inputs", unit.name)));
            }
            // Text that merely mentions the folder.
            (false, _) => code.push_str(literal),
        }
        rest = &from[end..];
    }
    code.push_str(rest);
    if let Some((path, (_, seen))) = copies.iter().find(|(_, (_, seen))| *seen != 1) {
        return Err(internal(format!("the generated source of `{}` includes {path} {seen} times, not once", unit.name)));
    }
    let entry = inside(&unit.src)?;
    put(&entry, code.as_bytes())?;
    Ok(entry)
}

/// Whether the compiler stopped over a `Json` value: one it names, or one of its methods called
/// on the `String` a `json` input or column is.
fn speaks_of_json(msg: &str) -> bool {
    msg.contains("json::Json")
        || msg.contains("kumi-rt/src/json.rs")
        || msg.lines().any(|l| {
            l.contains("found for struct `String`")
                && ["items", "path", "path_items", "text", "int", "float", "flag", "get", "walk"].iter().any(|m| l.contains(&format!("method named `{m}` ")))
        })
}

const JSON_HINT: &str = "\nkumi: a `json` input or column is a `String`; read it with `Json`:\n  let doc = Json::parse(&input.data).map_err(Error::Invalid)?;\n  doc.text(\"a.b\"), .int(\"n\"), .float(\"n\"), .flag(\"ok\") -> Option of the value at a path; doc.items(), .path_items(\"rows\") -> the items of an array\n  item.as_str(), item.as_int() -> Option of the value itself; to match: Json::Str(s), Int, Float, Bool, Arr, Obj, Null\n";

#[allow(clippy::too_many_arguments)]
fn compile_locked(
    unit: &Unit,
    kind: &str,
    rt: &Rt,
    root: &Path,
    release: bool,
    dir: &Path,
    key: &str,
    snap: &Path,
    place: &Lock,
    busy: Option<&Busy>,
    cgu_override: Option<usize>,
) -> Result<Built, String> {
    let dir = dir.to_path_buf();
    let root_s = root.to_string_lossy();
    if matches!(kind, "smeta" | "stest") {
        // Materialize per-script generated source in `.kumi/gen` only when actually compiled,
        // avoiding hundreds of unused disk reads/writes for unchanged scripts in large apps.
        let _ = keep_source(&unit.src, &unit.code, root, BUILD);
    }
    let entry = snapshot(unit, root, snap)?;
    // The compiler writes to a fixed place in the checkout too, for the same reason it reads
    // from one: where its output goes is among its arguments, and with another path on every
    // run it generates the code of the whole unit again instead of the part that changed.
    // The place is this unit's and this kind's. It is used under the same lock as the copy
    // (`place`), and under `busy`, which says that no compiler of an earlier build is still
    // writing there. Without `busy` there is no saying that, and the folder is one no other
    // process has ever written to.
    let fixed = root.join(".kumi").join("out").join(kind).join(&unit.name);
    let out = match busy {
        Some(_) => fixed,
        None => fixed.with_extension(format!("{}-{:016x}", std::process::id(), kumi_rt::run::fresh_seed())),
    };
    let _ = std::fs::remove_dir_all(&out);
    std::fs::create_dir_all(&out).map_err(|e| format!("{}: {e}", out.display()))?;
    let mut cmd = match busy {
        Some(busy) => busy.command(&rt.rustc).map_err(|e| format!("{}: {e}", snap.with_extension("busy").display()))?,
        None => Command::new(&rt.rustc),
    };
    cmd.arg("--edition=2024").arg("--crate-name").arg(&unit.name).arg(&entry);
    cmd.arg("--extern").arg(format!("kumi_rt={}", rt.rlib.display()));
    if let Some(rt_dir) = rt.rlib.parent() {
        cmd.arg("-L").arg(format!("dependency={}", rt_dir.display()));
    }
    cmd.arg("-L").arg(format!("dependency={}", rt.deps.display()));
    for (n, p) in &unit.externs {
        cmd.arg("--extern").arg(format!("{n}={}", p.display()));
        if let Some(dir) = p.parent() {
            cmd.arg("-L").arg(format!("dependency={}", dir.display()));
        }
    }
    cmd.arg("-C").arg(if release { "opt-level=2" } else { "opt-level=0" });
    cmd.arg("-C").arg("debuginfo=0").arg("-C").arg("overflow-checks=on");
    if release {
        cmd.args(strip_args(cfg!(target_vendor = "apple")));
        cmd.arg("-C").arg("embed-bitcode=no");
        if kind == "main" {
            // The runtime and hot dependencies are pre-optimized at `codegen-units=1` and cold
            // admin/setup code lives in `kumi_rt_cold` (`opt-level=s`), so the app binary links
            // without slow whole-program LTO while keeping size, RSS and throughput tight.
            let cgu = cgu_override.unwrap_or(4);
            cmd.arg("-C").arg("lto=off").arg("-C").arg(format!("codegen-units={cgu}"));
            if let Some(cold) = &rt.cold_rlib {
                cmd.arg("--cfg").arg("kumi_split_cold").arg("--extern").arg(format!("kumi_rt_cold={}", cold.display()));
            }
            // Drop unused C/Rust sections and unused dynamic libraries (e.g. libm.so) to trim binary & idle RSS.
            if cfg!(target_os = "linux") {
                cmd.arg("-C").arg("link-arg=-Wl,--as-needed").arg("-C").arg("link-arg=-Wl,--gc-sections");
            } else if cfg!(target_vendor = "apple") {
                cmd.arg("-C").arg("link-arg=-Wl,-dead_strip_dylibs").arg("-C").arg("link-arg=-Wl,-dead_strip");
            }
        } else if let Some(cgu) = cgu_override {
            cmd.arg("-C").arg(format!("codegen-units={cgu}"));
        }
    } else if incremental_enabled() {
        // Large batches seed per-script entries. Later narrow edits use smeta/stest
        // and cannot reuse a whole shard's incremental query graph.
        let batch = kind == "test-part" || (matches!(kind, "meta" | "test") && unit.files.len() > PER_SCRIPT_MAX);
        if !batch {
            cmd.arg("-C").arg(format!("incremental={}", root.join(".kumi").join("incr").join(kind).join(&unit.name).display()));
        }
    }
    if let Some(l) = linker_of(kind, rt, release) {
        cmd.args(&l.args);
    }
    if rt.dylib {
        cmd.arg("-C").arg("prefer-dynamic");
        if matches!(kind, "test" | "stest" | "trace") {
            if let Some(rt_dir) = rt.rlib.parent() {
                cmd.arg("-C").arg(format!("link-arg=-Wl,-rpath,{}", rt_dir.display()));
            }
            if let Some(sys_lib) = &rt.sysroot_lib {
                cmd.arg("-C").arg(format!("link-arg=-Wl,-rpath,{}", sys_lib.display()));
            }
        }
    }
    if !release {
        if let Some(cgu) = cgu_override {
            cmd.arg("-C").arg(format!("codegen-units={cgu}"));
        } else if matches!(kind, "test" | "meta") {
            // With incremental state the compiler splits a crate into up to 256 pieces. Sixteen
            // measured faster for multi-script shards after an edit and from nothing.
            cmd.arg("-C").arg("codegen-units=16");
        } else if kind == "smeta" {
            // Single-script check compiles fastest with 4 CGUs (measured 67 ms vs 85 ms at 1).
            cmd.arg("-C").arg("codegen-units=4");
        } else if kind == "stest" {
            // 2 CGUs measured fastest for single-script incremental test builds.
            cmd.arg("-C").arg("codegen-units=2");
        }
    }
    // Messages and artifacts name files as they are called in the checkout, wherever that
    // is and wherever the copy the compiler read was.
    // (The copy lies inside the app folder; of two prefixes that match, the compiler uses the later one.)
    cmd.arg(format!("--remap-path-prefix={root_s}=."));
    cmd.arg(format!("--remap-path-prefix={}=.", snap.display()));
    match kind {
        // LLVM bitcode still requests monomorphization and the late lints below,
        // but avoids machine instruction selection and assembly for batch checks.
        "meta" if !release && unit.files.len() > PER_SCRIPT_MAX => cmd.arg("--crate-type=rlib").arg("--emit=metadata,llvm-bc").arg("--out-dir").arg(&out),
        // A check asks for the shard's object code too, and throws it away (below). With
        // metadata alone the compiler stops after the type check, and what it finds only
        // later was missed by `kumi check` and reported by `kumi test` and `build`:
        // arithmetic that always overflows (`arithmetic_overflow`), an index that is always
        // out of range (`unconditional_panic`), both errors by default. The later passes run
        // when something is asked for that needs them. Of the ways to ask, object code costs
        // an edit the least, because unchanged parts of the shard are not generated again:
        // measured on a 300-script app, edit one script and check, 158 ms with metadata
        // alone, 167 ms with object code, 207 ms with the MIR written out as text.
        "meta" | "smeta" => cmd.arg("--crate-type=rlib").arg("--emit=metadata,obj").arg("--out-dir").arg(&out),
        "lib" => cmd.arg("--crate-type=rlib").arg("--emit=metadata,link").arg("--out-dir").arg(&out),
        "main-meta" => cmd.arg("--crate-type=bin").arg("--emit=metadata").arg("--out-dir").arg(&out),
        "main" => cmd.arg("--crate-type=bin").arg("-o").arg(out.join("app")),
        // Test binaries use kumi-rt's in-runtime test runner (`kumi_rt::test::run_suite`)
        // instead of `rustc --test` (which statically linked ~2.8 MB of `libtest` per binary).
        "test-part" => cmd.arg("--crate-type=rlib").arg("--cfg").arg("test").arg("--out-dir").arg(&out),
        "test" | "stest" => cmd.arg("--crate-type=bin").arg("--cfg").arg("test").arg("-o").arg(out.join("tests")),
        // A program of `kumi engines`: the shard with a `main` that makes its tests' calls.
        // It is built as a test build is (`cfg(test)`), without the test harness: what generated
        // code does differently under test (the cost of a password hash) it does here too.
        "trace" => cmd.arg("--crate-type=bin").arg("--cfg").arg("test").arg("-o").arg(out.join("trace")),
        other => return Err(format!("unknown unit kind {other}")),
    };
    let done = cmd.current_dir(root).output().map_err(|e| format!("cannot run rustc: {e}"))?;
    let stderr = without_run_params(&String::from_utf8_lossy(&done.stderr));
    if !done.status.success() {
        if busy.is_none() {
            let _ = std::fs::remove_dir_all(&out);
        }
        let mut msg = stderr;
        if msg.contains("unused `Result` that must be used") {
            msg.push_str("\nkumi: a query result was dropped. End the call with `?` (`cx.db.x(...)?;`). Do not use `let _ =`: it hides a failed query.\n");
        }
        if speaks_of_json(&msg) {
            msg.push_str(JSON_HINT);
        }
        if let Some(l) = linker_of(kind, rt, release).filter(|_| msg.contains("linking with")) {
            msg.push_str(&format!(
                "\nkumi: this build was linked with {}.\n  fix: KUMI_LINKER=default makes kumi leave the compiler's own linker in place\n",
                l.id
            ));
        }
        return Err(msg);
    }
    // A speculative test-part batch can only prove a clean result. If rustc has
    // anything to say, the ordinary shard compile supplies exact diagnostics and spans.
    if !stderr.trim().is_empty() && kind == "test-part" {
        return Err(stderr);
    }
    if !stderr.trim().is_empty() {
        eprint!("{stderr}");
    }
    if matches!(kind, "meta" | "smeta") {
        // The object code / bitcode of a check was made to be checked, not kept.
        for made in std::fs::read_dir(&out).into_iter().flatten().flatten() {
            if made.path().extension().is_some_and(|x| x == "o" || x == "bc") {
                let _ = std::fs::remove_file(made.path());
            }
        }
    }
    // What was made is moved out of the checkout into a folder of this process's own, and only
    // then is the place looked at again.
    let tmp = cache_dir().join("art").join(format!("{key}.tmp{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp).map_err(|e| e.to_string())?;
    let moved = move_all(&out, &tmp);
    if busy.is_none() {
        let _ = std::fs::remove_dir_all(&out);
    }
    if let Err(e) = moved {
        let _ = std::fs::remove_dir_all(&tmp);
        return Err(e);
    }
    // The copy was this process's alone from before it was written until now, unless this
    // process stood still for so long that another took its place. Then what the compiler
    // read is not known, and the result is not kept. (Whoever takes a place over writes its
    // name into the lock first and then waits for `busy`, which this process holds until it
    // returns from here: so a lock that still names this process says that nobody else wrote
    // to the copy or to the output place in the meantime.)
    if !place.still_held() {
        let _ = std::fs::remove_dir_all(&tmp);
        return Err(format!(
            "kumi: this build of `{}` was interrupted for so long that another kumi took over its place in .kumi/; nothing was stored. Run the command again.",
            unit.name
        ));
    }
    // An artifact is marked good when what later runs take from it is there.
    let made = match kind {
        "test" | "stest" => "tests".to_string(),
        "main" => "app".to_string(),
        "lib" | "test-part" => format!("lib{}.rlib", unit.name),
        _ => String::new(),
    };
    let whole = match made.is_empty() {
        true => std::fs::read_dir(&tmp).is_ok_and(|mut d| d.next().is_some()),
        false => tmp.join(&made).is_file(),
    };
    if !whole {
        let _ = std::fs::remove_dir_all(&tmp);
        return Err(format!(
            "kumi: the compiler reported success for `{}` and left no {}; nothing was stored.",
            unit.name,
            if made.is_empty() { "output" } else { &made }
        ));
    }
    std::fs::write(tmp.join("ok"), "").map_err(|e| e.to_string())?;
    let _ = std::fs::remove_dir_all(&dir);
    if std::fs::rename(&tmp, &dir).is_err() {
        // Another process stored the same artifact first.
        let _ = std::fs::remove_dir_all(&tmp);
    }
    Ok(Built { dir, cached: false })
}

/// Move every file in `from` into `to`: a rename where both lie on one file system, a copy
/// where they do not.
fn move_all(from: &Path, to: &Path) -> Result<(), String> {
    for e in std::fs::read_dir(from).map_err(|e| format!("{}: {e}", from.display()))?.flatten() {
        let (src, dest) = (e.path(), to.join(e.file_name()));
        if std::fs::rename(&src, &dest).is_err() {
            std::fs::copy(&src, &dest).map_err(|e| format!("{}: {e}", dest.display()))?;
            let _ = std::fs::remove_file(&src);
        }
    }
    Ok(())
}

fn key_name(dir: &Path) -> String {
    dir.file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default()
}

/// Run `f` over `items` on all cores, keeping the results in order.
fn parallel<T: Sync, R: Send>(items: &[T], f: impl Fn(&T) -> R + Sync) -> Vec<R> {
    if items.len() <= 1 {
        return items.iter().map(f).collect();
    }
    let next = AtomicUsize::new(0);
    let out: Mutex<Vec<Option<R>>> = Mutex::new(items.iter().map(|_| None).collect());
    let workers = available_cpus().min(items.len().max(1));
    std::thread::scope(|s| {
        for _ in 0..workers {
            s.spawn(|| {
                loop {
                    let i = next.fetch_add(1, Ordering::Relaxed);
                    if i >= items.len() {
                        break;
                    }
                    let r = f(&items[i]);
                    out.lock().unwrap()[i] = Some(r);
                }
            });
        }
    });
    out.into_inner().unwrap().into_iter().map(|r| r.unwrap()).collect()
}

/// Up to this many changed scripts in a multi-script shard are checked or tested individually
/// rather than recompiling the whole shard. Beyond it (e.g. cold build of a 25-script shard),
/// compiling the shard as one unit is faster.
const PER_SCRIPT_MAX: usize = 3;

fn bounds_env_for(specs: &[&crate::spec::Spec]) -> String {
    let mut items = Vec::new();
    for s in specs {
        for f in &s.input {
            if matches!(f.ty, crate::spec::Ty::Int | crate::spec::Ty::Text) {
                if let Some(lo) = f.min {
                    items.push(format!("{}:{}:min={lo}", s.id, f.name));
                }
                if let Some(hi) = f.max {
                    items.push(format!("{}:{}:max={hi}", s.id, f.name));
                }
            }
        }
    }
    items.sort();
    items.join(";")
}

fn pass_file_name(pg_stamp: Option<&str>, bounds_env: &str) -> String {
    let b = if bounds_env.is_empty() { String::new() } else { format!("-b{}", &key_of(&[bounds_env])[..12]) };
    match pg_stamp {
        None => format!("pass{b}"),
        Some(st) => format!("pass-{st}{b}"),
    }
}

#[derive(Clone)]
struct SharedDep {
    name: String,
    rlib: PathBuf,
    key: String,
}

fn helper_files_for(app: &App, stems: &[String]) -> Vec<(PathBuf, Vec<u8>)> {
    stems
        .iter()
        .filter_map(|stem| app.helpers.iter().find(|(k, _)| k == stem))
        .filter(|(_, src)| {
            !src.lines().any(|l| {
                let t = l.trim_start();
                t.starts_with("//!") || t.starts_with("#![")
            })
        })
        .map(|(stem, src)| (app.root.join("helpers").join(format!("{stem}.rs")), src.as_bytes().to_vec()))
        .collect()
}

/// Build the topological sequence of shared library units: `kumi_app_types` (when `types.toml`
/// exists) followed by one `kumi_h_<stem>` crate per helper strongly-connected component.
fn shared_units(app: &App, gen_dir: &Path) -> Result<Vec<(Unit, Vec<String>)>, String> {
    let mut out = Vec::new();
    if !app.shared_types.is_empty() {
        let code = codegen::types_crate_code(app);
        let src = gen_dir.join(format!("{}.rs", codegen::TYPES_CRATE));
        let sum = keep_source(&src, &code, &app.root, BUILD)?;
        out.push((
            Unit { name: codegen::TYPES_CRATE.to_string(), src, code, sum, files: Vec::new(), externs: Vec::new(), dep_keys: String::new() },
            Vec::new(),
        ));
    }
    let groups = codegen::helper_groups(app);
    for g in groups {
        let code = codegen::helper_group_code(app, g, groups);
        let src = gen_dir.join(format!("{}.rs", g.crate_name));
        let sum = keep_source(&src, &code, &app.root, BUILD)?;
        let files = helper_files_for(app, &g.stems);
        out.push((Unit { name: g.crate_name.clone(), src, code, sum, files, externs: Vec::new(), dep_keys: String::new() }, g.all_dep_crates.clone()));
    }
    Ok(out)
}

/// Compile `kumi_app_types` and each needed per-helper rlib in topological order so editing one
/// helper leaves unrelated helpers and shards cached (and filtered `kumi test <shard>` never
/// compiles unrelated helpers).
fn compile_shared(
    app: &App,
    gen_dir: &Path,
    rt: &Rt,
    release: bool,
    fresh: bool,
    needed: Option<&std::collections::BTreeSet<String>>,
) -> Result<(Vec<SharedDep>, usize, usize), String> {
    let units = shared_units(app, gen_dir)?;
    let mut keep: Option<std::collections::BTreeSet<String>> = needed.cloned();
    if let Some(k) = &mut keep {
        // Transitive closure over helper dep_names so any required helper pulls its deps.
        for (u, dep_names) in units.iter().rev() {
            if k.contains(&u.name) {
                for dn in dep_names {
                    k.insert(dn.clone());
                }
            }
        }
    }
    // Plan in the original order (also the order used in shard keys), but send
    // independent misses to rustc together. Cached helpers need no worker threads.
    let mut compiled: Vec<SharedDep> = Vec::with_capacity(units.len());
    let mut levels = std::collections::BTreeMap::new();
    let mut batches: Vec<Vec<(Unit, String)>> = Vec::new();
    let (mut built, mut cached) = (0usize, 0usize);
    for (mut u, dep_names) in units {
        if keep.as_ref().is_some_and(|k| !k.contains(&u.name)) {
            continue;
        }
        let mut level = 0;
        for dn in &dep_names {
            if let Some(d) = compiled.iter().find(|x| &x.name == dn) {
                u.externs.push((d.name.clone(), d.rlib.clone()));
                u.dep_keys.push_str(&d.key);
                if let Some(&prior) = levels.get(dn) {
                    level = level.max(prior + 1);
                }
            }
        }
        let key = unit_key(&u, "lib", rt, &app.root, release);
        let dir = cache_dir().join("art").join(&key);
        let rlib = dir.join(format!("lib{}.rlib", u.name));
        compiled.push(SharedDep { name: u.name.clone(), rlib, key: key.clone() });
        if !fresh && dir.join("ok").exists() {
            touch(&dir);
            cached += 1;
        } else {
            levels.insert(u.name.clone(), level);
            if level == batches.len() {
                batches.push(Vec::new());
            }
            batches[level].push((u, key));
        }
    }
    for batch in batches {
        for result in parallel(&batch, |(unit, key)| compile_keyed(unit, key, "lib", rt, &app.root, release, fresh)) {
            if result?.cached {
                cached += 1;
            } else {
                built += 1;
            }
        }
    }
    Ok((compiled, built, cached))
}

fn attach_shared(u: &mut Unit, shared: &[SharedDep]) {
    if shared.is_empty() {
        return;
    }
    // Scan the generated source once, even when there are dozens of
    // helpers. Keep externs and dependency keys in the original order.
    let names: std::collections::BTreeSet<&str> = u.code.split("extern crate ").skip(1).filter_map(|s| s.split_once(';').map(|(name, _)| name)).collect();
    for d in shared {
        if names.contains(d.name.as_str()) {
            u.externs.push((d.name.clone(), d.rlib.clone()));
            u.dep_keys.push_str(&d.key);
        }
    }
}

/// Shared crate-root `__kumi_test_consts` source and precomputed checksum, computed once
/// per test run instead of copying and SHA-256 hashing `SCHEMA`/`APP_SEED` for every script.
struct TestConsts {
    plain_code: String,
    plain_sum: String,
    watch_code: Option<String>,
    watch_sum: Option<String>,
}

impl TestConsts {
    fn new(app: &App, need_watch: bool) -> Self {
        let plain_code = codegen::test_consts_mod(app, false);
        let plain_sum = code_sum(&plain_code, &app.root);
        let (watch_code, watch_sum) = if need_watch {
            let code = codegen::test_consts_mod(app, true);
            let sum = code_sum(&code, &app.root);
            (Some(code), Some(sum))
        } else {
            (None, None)
        };
        Self { plain_code, plain_sum, watch_code, watch_sum }
    }

    fn code(&self, need_watch: bool) -> &str {
        if need_watch { self.watch_code.as_deref().unwrap_or(&self.plain_code) } else { &self.plain_code }
    }

    fn sum(&self, need_watch: bool) -> &str {
        if need_watch { self.watch_sum.as_deref().unwrap_or(&self.plain_sum) } else { &self.plain_sum }
    }
}

fn script_unit(
    app: &App,
    gen_dir: &Path,
    s: &crate::spec::Spec,
    include_tests: bool,
    dynamic_bounds: bool,
    test_consts: Option<&TestConsts>,
    d: &mut crate::diag::Diags,
) -> Result<Unit, String> {
    let code = if include_tests && test_consts.is_some() {
        codegen::script_root_body_for(app, s, true, dynamic_bounds, d)
    } else {
        codegen::script_root_for(app, s, include_tests, dynamic_bounds, d)
    };
    let suffix = if include_tests { "t" } else { "c" };
    let name = format!("s_{}_{}", codegen::shard_crate(&s.shard), s.name);
    let src = gen_dir.join(format!("{name}_{suffix}.rs"));
    let body_sum = code_sum(&code, &app.root);
    let sum = match test_consts.filter(|_| include_tests) {
        Some(tc) => {
            let need_watch = s.examples.iter().any(|ex| !ex.pushes.is_empty());
            key_of(&[&body_sum, tc.sum(need_watch)])
        }
        None => body_sum,
    };
    let deps = codegen::script_deps(app, s);
    let files: Vec<(PathBuf, Vec<u8>)> = deps.into_iter().map(|dep| (dep.dir.join("body.rs"), dep.body.clone().into_bytes())).collect();
    Ok(Unit { name, src, code, sum, files, externs: Vec::new(), dep_keys: String::new() })
}

fn stamp_script_marker(key: &str, file: &str, body: &str) {
    let dir = cache_dir().join("art").join(key);
    let _ = std::fs::create_dir_all(&dir);
    let _ = std::fs::write(dir.join(file), body);
}

fn script_check_cached(key: &str) -> bool {
    let dir = cache_dir().join("art").join(key);
    dir.join("ok").exists() || dir.join("checked").exists()
}

fn script_pass_file(key: &str, pg_stamp: Option<&str>, bounds_env: &str) -> PathBuf {
    cache_dir().join("art").join(key).join(pass_file_name(pg_stamp, bounds_env))
}

fn cached_script_whole_bin(skey: &str) -> Option<PathBuf> {
    let wkey = std::fs::read_to_string(cache_dir().join("art").join(skey).join("whole")).ok()?;
    let wkey = wkey.trim();
    if wkey.len() != 32 || !wkey.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let wdir = cache_dir().join("art").join(wkey);
    if wdir.join("ok").exists() && wdir.join("tests").exists() {
        touch(&wdir);
        Some(wdir.join("tests"))
    } else {
        None
    }
}

/// Use idle workers when a single large shard determines the length of a cold
/// test. Compile independent groups in parallel, then link one runner, preserving
/// test order, shared process state and failure reporting. A compiler diagnostic
/// in a part sends us back to the original source before running any tests.
fn split_tests(app: &App, rt: &Rt, shard: &str, specs: &[&crate::spec::Spec], whole: &Unit, workers: usize) -> Option<Unit> {
    let mut runner = Unit {
        name: format!("{}_runner", whole.name),
        src: whole.src.clone(),
        code: "fn main() { ::kumi_rt::test::run_suite(&[\n".to_string(),
        sum: String::new(),
        files: Vec::new(),
        externs: Vec::new(),
        dep_keys: String::new(),
    };
    let mut diags = crate::diag::Diags::default();
    let mut parts = Vec::new();
    for (i, chunk) in specs.chunks(specs.len().div_ceil(workers)).enumerate() {
        let name = format!("{}_part_{i}", whole.name);
        let code = codegen::test_part(app, shard, chunk, &name, &mut runner.code, &mut diags);
        let files = chunk.iter().map(|s| (s.dir.join("body.rs"), s.body.clone().into_bytes())).collect();
        let sum = code_sum(&code, &app.root);
        parts.push(Unit { name, src: whole.src.clone(), code, sum, files, externs: Vec::new(), dep_keys: String::new() });
    }
    if !diags.list.is_empty() {
        return None;
    }
    let built = parallel(&parts, |part| {
        let key = unit_key(part, "test-part", rt, &app.root, false);
        compile_keyed_cgu(part, &key, "test-part", rt, &app.root, false, false, Some(1))
    });
    for (part, b) in parts.iter().zip(built) {
        let dir = b.ok()?.dir;
        runner.dep_keys.push_str(&key_name(&dir));
        runner.externs.push((part.name.clone(), dir.join(format!("lib{}.rlib", part.name))));
    }
    runner.code.push_str("    ]); }\n");
    runner.sum = code_sum(&runner.code, &app.root);
    Some(runner)
}

fn run_test_binary(
    bin: &Path,
    app_root: &Path,
    shard: &str,
    postgres: bool,
    name_filters: &[&str],
    bounds_env: &str,
    single_script: bool,
) -> Result<(usize, Vec<String>), ShardFail> {
    let fail = |msg: String| ShardFail { msg, rejected: false, passed: Vec::new(), failed: Vec::new() };
    let mut cmd = Command::new(bin);
    cmd.arg("--color=never");
    // For single-script SQLite runs, executing sequentially on 1 thread avoids spawning a pool
    // of threads that each open a fresh in-memory SQLite DB and re-execute fixtures separately.
    if !postgres && single_script && std::env::var_os("RUST_TEST_THREADS").is_none() {
        cmd.env("RUST_TEST_THREADS", "1");
    }
    if !bounds_env.is_empty() {
        cmd.env("KUMI_TEST_BOUNDS", bounds_env);
    }
    if postgres {
        cmd.envs(crate::pg::test_env().map_err(fail)?);
    }
    cmd.args(name_filters);
    let out = cmd.current_dir(app_root).output().map_err(|e| fail(format!("cannot run tests: {e}")))?;
    let stdout = String::from_utf8_lossy(&out.stdout);
    let text = format!("{stdout}{}", String::from_utf8_lossy(&out.stderr));
    let named = |end: &str| -> Vec<String> { stdout.lines().filter_map(|l| l.strip_prefix("test ")?.strip_suffix(end)).map(str::to_string).collect() };
    if !out.status.success() {
        let passed_names = named(" ... ok");
        let failed_names = named(" ... FAILED");
        let failures = failures_only(&text);
        let msg = if !text.contains("test result:") || failures.trim().is_empty() {
            let unfinished = list_unfinished_tests(bin, app_root, name_filters, &passed_names, &failed_names);
            format_crash_failure(shard, out.status, &text, &unfinished)
        } else {
            format!("tests failed in shard `{shard}`:\n{failures}{}", in_short(&failures))
        };
        return Err(ShardFail { msg, rejected: false, passed: passed_names, failed: failed_names });
    }
    let passed: usize = text.lines().filter_map(|l| l.strip_prefix("test result: ok. ")).filter_map(|l| l.split(' ').next()?.parse::<usize>().ok()).sum();
    Ok((passed, named(" ... ok")))
}

/// Generate code and compile. `app` must already have passed L0 and L1.
pub fn run(app: &App, mode: Mode, opts: &Opts, diags: &mut crate::diag::Diags) -> Result<Report, String> {
    run_with(app, mode, opts, diags, &mut Detail::default(), None)
}

/// `run`, also saying what it found shard by shard (`detail`) and, in test mode, which
/// shards' tests it is about to build and run (`before_tests`).
pub fn run_with(
    app: &App,
    mode: Mode,
    opts: &Opts,
    diags: &mut crate::diag::Diags,
    detail: &mut Detail,
    before_tests: Option<BeforeTests>,
) -> Result<Report, String> {
    let mut run = || run_indexed(app, mode, opts, diags, detail, before_tests);
    if mode == Mode::Test { crate::plan::with_invariant_index(app, run) } else { run() }
}

fn run_indexed(
    app: &App,
    mode: Mode,
    opts: &Opts,
    diags: &mut crate::diag::Diags,
    detail: &mut Detail,
    before_tests: Option<BeforeTests>,
) -> Result<Report, String> {
    let started = std::time::SystemTime::now();
    let mut report = Report::default();
    let gen_dir = app.root.join(".kumi").join("gen");
    std::fs::create_dir_all(&gen_dir).map_err(|e| e.to_string())?;
    let mut shards: Vec<String> = app.specs.iter().map(|s| s.shard.clone()).collect();
    shards.dedup();
    shards.retain(|s| !opts.skip.contains(s));
    let include_tests = mode == Mode::Test;
    let dynamic_bounds = matches!(mode, Mode::Check | Mode::Test) && !opts.release;
    let mut all_shard_names: Vec<&str> = shards.iter().map(String::as_str).collect();
    if include_tests && !app.helper_tests.is_empty() {
        all_shard_names.push("helpers");
    }
    let (only_shard, name_filter) = if include_tests { read_filter(opts.filter.as_deref(), &all_shard_names) } else { (None, None) };
    let total_test_shards = shards.len() + usize::from(include_tests && !app.helper_tests.is_empty());
    // Narrow shards BEFORE eager per-script codegen & SHA-256 hashing so `--affected` or
    // targeted `kumi test <shard>/<script>` runs never generate/hash excluded shards or scripts.
    let gen_shards: Vec<String> = if include_tests {
        shards.iter().filter(|s| opts.picks(s, None) && only_shard.as_deref().is_none_or(|only| s.as_str() == only)).cloned().collect()
    } else {
        shards.clone()
    };
    let test_consts = if include_tests {
        let need_watch = app
            .specs
            .iter()
            .any(|s| gen_shards.iter().any(|sh| sh == &s.shard) && opts.picks(&s.shard, Some(&s.name)) && s.examples.iter().any(|ex| !ex.pushes.is_empty()));
        Some(TestConsts::new(app, need_watch))
    } else {
        None
    };
    // Generate shard units (for Build, or single-script shards, or initial diagnostics).
    // For multi-script shards in Check/Test we generate per-script units so a 1-script edit
    // compiles only that script instead of the whole shard.
    struct ScriptGen {
        name: String,
        unit: Unit,
        bounds: String,
        /// `Some(need_watch)` for per-script test units whose `__kumi_test_consts` module is
        /// appended lazily on compile; `None` for Check units and standalone helper tests.
        test_consts_watch: Option<bool>,
    }
    struct ShardGen {
        shard: String,
        whole: Option<Unit>,
        whole_bounds: String,
        scripts: Vec<ScriptGen>,
    }
    // On `--fresh` runs of large multi-script shards, compile the whole shard directly instead
    // of generating and writing hundreds of per-script files that will not be compiled.
    let generated = parallel(&gen_shards, |shard| -> Result<(Option<ShardGen>, crate::diag::Diags), String> {
        let mut found = crate::diag::Diags::default();
        let shard_specs: Vec<&crate::spec::Spec> = app.specs.iter().filter(|s| &s.shard == shard).collect();
        let specs_count = shard_specs.len();
        let target_specs: Vec<&crate::spec::Spec> = if include_tests {
            let picked: Vec<&crate::spec::Spec> =
                if opts.only.is_some() { shard_specs.iter().copied().filter(|s| opts.picks(shard, Some(&s.name))).collect() } else { shard_specs.clone() };
            scripts_to_run(shard, &picked, |s| &s.name, name_filter.as_deref()).into_iter().copied().collect()
        } else {
            shard_specs.clone()
        };
        if include_tests && target_specs.is_empty() {
            return Ok((Some(ShardGen { shard: shard.clone(), whole: None, whole_bounds: String::new(), scripts: Vec::new() }), found));
        }
        let whole_picked = !include_tests || (target_specs.len() == specs_count && name_filter.is_none());
        let batch_fresh = opts.fresh && specs_count > PER_SCRIPT_MAX && matches!(mode, Mode::Check | Mode::Test) && whole_picked;
        if mode == Mode::Build || specs_count <= 1 || batch_fresh {
            let code = codegen::shard_code_for(app, shard, include_tests, dynamic_bounds, &mut found);
            if !found.list.is_empty() {
                return Ok((None, found));
            }
            let src = gen_dir.join(format!("{}.rs", codegen::shard_crate(shard)));
            let sum = keep_source(&src, &code, &app.root, BUILD)?;
            let files: Vec<(PathBuf, Vec<u8>)> = shard_specs.iter().map(|s| (s.dir.join("body.rs"), s.body.clone().into_bytes())).collect();
            let whole_bounds = if dynamic_bounds { bounds_env_for(&shard_specs) } else { String::new() };
            let u = Unit { name: codegen::shard_crate(shard), src, code, sum, files, externs: Vec::new(), dep_keys: String::new() };
            return Ok((Some(ShardGen { shard: shard.clone(), whole: Some(u), whole_bounds, scripts: Vec::new() }), found));
        }
        // Multi-script shard in Check or Test: generate only selected per-script units in parallel across shards.
        let mut scripts = Vec::with_capacity(target_specs.len());
        for s in &target_specs {
            let su = script_unit(app, &gen_dir, s, include_tests, dynamic_bounds, test_consts.as_ref(), &mut found)?;
            let sb = if dynamic_bounds {
                let deps = codegen::script_deps(app, s);
                bounds_env_for(&deps)
            } else {
                String::new()
            };
            let test_consts_watch = include_tests.then(|| s.examples.iter().any(|ex| !ex.pushes.is_empty()));
            scripts.push(ScriptGen { name: s.name.clone(), unit: su, bounds: sb, test_consts_watch });
        }
        if !found.list.is_empty() {
            return Ok((None, found));
        }
        Ok((Some(ShardGen { shard: shard.clone(), whole: None, whole_bounds: String::new(), scripts }), found))
    });
    let mut shard_gens = Vec::new();
    for (shard, generated) in gen_shards.iter().zip(generated) {
        let (sg, found) = generated?;
        diags.list.extend(found.list);
        match sg {
            Some(sg) => shard_gens.push(sg),
            None => report.skipped.push(shard.clone()),
        }
    }
    // Standalone unit tests in `helpers/*_test.rs`: compiled and run by `kumi test` only,
    // one isolated unit per test file so a broken file never blocks the others.
    if mode == Mode::Test && !app.helper_tests.is_empty() && opts.picks("helpers", None) && only_shard.as_deref().is_none_or(|only| only == "helpers") {
        let picked: Vec<_> = app
            .helper_tests
            .iter()
            .filter_map(|ht| {
                let short = ht.0.strip_suffix("_test").unwrap_or(&ht.0).to_string();
                opts.picks("helpers", Some(&short)).then_some((short, ht))
            })
            .collect();
        let chosen = scripts_to_run("helpers", &picked, |(short, _)| short, name_filter.as_deref());
        let mut scripts = Vec::with_capacity(chosen.len());
        for (short, (stem, src_body, fns)) in chosen {
            let code = codegen::helper_test_unit_code(app, stem, src_body, fns);
            let unit_name = format!("kumi_helper_test_{stem}");
            let src = gen_dir.join(format!("{unit_name}.rs"));
            let sum = keep_source(&src, &code, &app.root, BUILD)?;
            let u = Unit { name: unit_name, src, code, sum, files: Vec::new(), externs: Vec::new(), dep_keys: String::new() };
            scripts.push(ScriptGen { name: short.clone(), unit: u, bounds: String::new(), test_consts_watch: None });
        }
        shard_gens.push(ShardGen { shard: "helpers".to_string(), whole: None, whole_bounds: String::new(), scripts });
    }
    report.shards = if include_tests && opts.only.is_none() { total_test_shards.saturating_sub(report.skipped.len()) } else { shard_gens.len() };
    // The app as a whole (its routing table, its binary) needs every shard.
    let partial = !opts.skip.is_empty() || !report.skipped.is_empty();
    if partial && mode == Mode::Build {
        return Err(String::new());
    }
    let need_main = !partial && mode != Mode::Test;
    let main_src = gen_dir.join("main.rs");
    let main_code = if need_main { codegen::main_rs(app) } else { String::new() };
    let main_sum = if need_main { keep_source(&main_src, &main_code, &app.root, BUILD)? } else { String::new() };
    // A filter that names a skipped shard, or a script in one, has nothing to run.
    if let Some(f) = opts.filter.as_deref().filter(|_| mode == Mode::Test) {
        let named = f.split('/').next().unwrap_or(f);
        if opts.skip.contains(named) || report.skipped.iter().any(|s| s == named) {
            return Err(format!("kumi: nothing was run: `{f}` is in shard `{named}`, which has problems of its own (listed above)."));
        }
    }

    // Every shard was left out: nothing to compile or run.
    if shard_gens.is_empty() && partial {
        return Ok(report);
    }
    let fts5 = app_uses_fts5(app);
    let need_dev_linker = matches!(mode, Mode::Test | Mode::Build) && !opts.release;
    let need_release_linker = mode == Mode::Build && opts.release;
    let tc = toolchain_for(&app.root, need_dev_linker, need_release_linker)?;
    report.rustc_version = tc.vv.lines().next().unwrap_or("").trim().to_string();
    if let (Mode::Build, Some(tell)) = (mode, detail.before_build) {
        // What of this build the cache does not have, worked out from the same recipes the
        // build uses, and said before the first compiler starts.
        let cache = cache_dir();
        let dep_line = rt_dep_lines().unwrap_or_default();
        let (_, _, deps_key) = deps_recipe_for(&tc, &dep_line, fts5);
        let deps_dir = crate::prebuilt::dependency_dir(&cache, &deps_key);
        let deps_rlibs = deps_dir.join("target").join(DEPS_PROFILE).join("deps");
        // Never memoize a partial set while another process is adopting it.
        let deps_fp = if deps_dir.join("ok").exists() { deps_fingerprint(&deps_rlibs) } else { String::new() };
        let (_, key) = rt_recipe(opts.release, false, &deps_key, &deps_fp);
        let rt_dir = cache.join("rt").join(&key);
        let planned = Rt {
            rlib: rt_dir.join("libkumi_rt.rlib"),
            cold_rlib: opts.release.then(|| rt_dir.join("libkumi_rt_cold.rlib")),
            deps: deps_rlibs,
            key,
            rustc: tc.rustc.clone(),
            linker: tc.linker.clone(),
            release_linker: tc.release_linker.clone(),
            dylib: false,
            sysroot_lib: tc.sysroot_lib(),
        };
        let mut planned_shared: Vec<(String, String)> = Vec::new();
        for (mut su, dep_names) in shared_units(app, &gen_dir)? {
            for dn in &dep_names {
                if let Some((_, k)) = planned_shared.iter().find(|(n, _)| n == dn) {
                    su.dep_keys.push_str(k);
                }
            }
            let k = unit_key(&su, "lib", &planned, &app.root, opts.release);
            planned_shared.push((su.name, k));
        }
        let stored = |u: &Unit| {
            let mut probe = Unit {
                name: u.name.clone(),
                src: u.src.clone(),
                code: u.code.clone(),
                sum: u.sum.clone(),
                files: u.files.clone(),
                externs: u.externs.clone(),
                dep_keys: u.dep_keys.clone(),
            };
            for (sn, sk) in &planned_shared {
                if probe.code.contains(&format!("extern crate {sn};")) {
                    probe.dep_keys.push_str(sk);
                }
            }
            cache.join("art").join(unit_key(&probe, "lib", &planned, &app.root, opts.release)).join("ok").exists()
        };
        let shards = shard_gens.iter().filter_map(|sg| sg.whole.as_ref()).filter(|u| opts.fresh || !stored(u)).count();
        let building = Building { deps: !deps_dir.join("ok").exists(), runtime: !rt_dir.join("ok").exists(), shards, of: shard_gens.len() };
        if building.deps || building.runtime || building.shards > 0 {
            tell(&building);
        }
    }
    let use_dylib = matches!(mode, Mode::Check | Mode::Test) && !opts.release;
    let rt = runtime(opts.release, use_dylib, fts5, &tc, &mut report)?;
    report.rt_key = rt.key.clone();

    // In filtered `kumi test`, only compile helper crates referenced by the selected shards so
    // an unrelated broken helper does not block testing another shard.
    let needed_shared: Option<std::collections::BTreeSet<String>> = if mode == Mode::Test {
        let mut set = std::collections::BTreeSet::new();
        let scan_externs = |code: &str, out: &mut std::collections::BTreeSet<String>| {
            for line in code.lines() {
                if let Some(rest) = line.strip_prefix("extern crate ")
                    && let Some(name) = rest.strip_suffix(';')
                {
                    out.insert(name.to_string());
                }
            }
        };
        for sg in &shard_gens {
            let shard = sg.shard.as_str();
            if only_shard.as_deref().is_some_and(|s| shard != s) || !opts.picks(shard, None) {
                continue;
            }
            if let Some(u) = &sg.whole {
                scan_externs(&u.code, &mut set);
            }
            for sc in scripts_to_run(shard, &sg.scripts, |sc| &sc.name, name_filter.as_deref()) {
                scan_externs(&sc.unit.code, &mut set);
            }
        }
        Some(set)
    } else {
        None
    };

    // Compile `types.toml` and per-helper SCC rlibs before compiling shards so editing one helper
    // only rebuilds the shards that actually depend on it.
    let shared_deps: Vec<SharedDep> = match compile_shared(app, &gen_dir, &rt, opts.release, opts.fresh, needed_shared.as_ref()) {
        Ok((deps, built, cached)) => {
            report.built += built;
            report.cached += cached;
            for d in &deps {
                report.artifacts.push((d.name.clone(), d.key.clone()));
            }
            deps
        }
        Err(e) => {
            detail.rejected.push(("helpers".to_string(), e.clone()));
            return Err(e);
        }
    };
    for sg in &mut shard_gens {
        if let Some(u) = &mut sg.whole {
            attach_shared(u, &shared_deps);
        }
        for sc in &mut sg.scripts {
            attach_shared(&mut sc.unit, &shared_deps);
        }
    }

    let kind = match mode {
        Mode::Check => "meta",
        Mode::Test => "test",
        Mode::Build => "lib",
    };
    if mode == Mode::Test {
        let selected: Vec<&ShardGen> = shard_gens
            .iter()
            .filter(|sg| {
                let shard = sg.shard.as_str();
                only_shard.as_deref().is_none_or(|s| shard == s) && opts.picks(shard, None)
            })
            .collect();
        // A test binary of a Postgres app runs against a server, so a pass is remembered for
        // that server and that version of it, not for the binary alone.
        let postgres = app.database == crate::spec::Database::Postgres;
        let pg_stamp =
            if postgres { Some(key_of(&[&crate::pg::server_stamp().map_err(|p| format!("{}\n  fix: {}", p.msg, p.fix))?])[..16].to_string()) } else { None };
        let pass_file = |b: &Built, bounds_env: &str| -> PathBuf { b.dir.join(pass_file_name(pg_stamp.as_deref(), bounds_env)) };
        // Precompute keys per shard (whole unit key for 1-script shards, per-script keys for multi-script shards).
        struct ScriptTestKey<'a> {
            name: String,
            unit: &'a Unit,
            key: String,
            bounds: &'a str,
            test_consts_watch: Option<bool>,
        }
        struct TestPlan<'a> {
            sg: &'a ShardGen,
            whole_key: Option<String>,
            script_keys: Vec<ScriptTestKey<'a>>,
        }
        let plans: Vec<TestPlan<'_>> = parallel(&selected, |sg| {
            if let Some(u) = &sg.whole {
                TestPlan { sg, whole_key: Some(unit_key(u, "test", &rt, &app.root, opts.release)), script_keys: Vec::new() }
            } else {
                let sks: Vec<ScriptTestKey<'_>> = sg
                    .scripts
                    .iter()
                    .map(|sc| ScriptTestKey {
                        name: sc.name.clone(),
                        unit: &sc.unit,
                        key: unit_key(&sc.unit, "stest", &rt, &app.root, opts.release),
                        bounds: sc.bounds.as_str(),
                        test_consts_watch: sc.test_consts_watch,
                    })
                    .collect();
                TestPlan { sg, whole_key: None, script_keys: sks }
            }
        });
        if let Some(tell) = before_tests {
            let remembered = |tp: &TestPlan<'_>| -> bool {
                if name_filter.is_some() || opts.fresh {
                    return false;
                }
                if let Some(key) = &tp.whole_key {
                    let dir = cache_dir().join("art").join(key);
                    dir.join("ok").exists() && pass_file(&Built { dir, cached: true }, &tp.sg.whole_bounds).exists()
                } else {
                    tp.script_keys.iter().all(|sk| script_pass_file(&sk.key, pg_stamp.as_deref(), sk.bounds).exists())
                }
            };
            let live: Vec<String> = plans.iter().filter(|tp| !remembered(tp)).map(|tp| tp.sg.shard.clone()).collect();
            tell(&live);
        }
        let serial_tests = std::env::var("RUST_TEST_THREADS").as_deref() == Ok("1");
        let batch_test_cgu = if plans.len() >= 4 { Some(2) } else { None };
        let run_plans = |tp: &TestPlan<'_>| -> Result<(bool, bool, usize, Vec<String>), ShardFail> {
            let shard = tp.sg.shard.as_str();
            let fail = |msg: String| ShardFail { msg, rejected: false, passed: Vec::new(), failed: Vec::new() };
            // Single-script shard (or `--fresh` batch shard): compile and run whole shard.
            if let (Some(u), Some(key)) = (&tp.sg.whole, &tp.whole_key) {
                let b = compile_keyed_cgu(u, key, "test", &rt, &app.root, opts.release, opts.fresh, batch_test_cgu).map_err(|msg| ShardFail {
                    msg,
                    rejected: true,
                    passed: Vec::new(),
                    failed: Vec::new(),
                })?;
                if name_filter.is_none()
                    && !opts.fresh
                    && let Some(n) = std::fs::read_to_string(pass_file(&b, &tp.sg.whole_bounds)).ok().and_then(|t| t.trim().parse().ok())
                {
                    return Ok((b.cached, true, n, Vec::new()));
                }
                let shard_specs: Vec<&crate::spec::Spec> = app.specs.iter().filter(|s| s.shard == shard).collect();
                let (passed, names) = run_test_binary(
                    &b.dir.join("tests"),
                    &app.root,
                    shard,
                    postgres,
                    name_filter.as_deref().as_slice(),
                    &tp.sg.whole_bounds,
                    shard_specs.len() <= 1,
                )?;
                if name_filter.is_none() {
                    let _ = std::fs::write(pass_file(&b, &tp.sg.whole_bounds), passed.to_string());
                    // When `--fresh` took the whole-shard fast path for a multi-script shard, stamp
                    // per-script pass markers in memory so a subsequent edit only tests the edited script.
                    if shard_specs.len() > 1 {
                        let mut counts: std::collections::HashMap<&str, usize> = std::collections::HashMap::new();
                        for n in &names {
                            if let Some(sname) = n.split("::").next() {
                                *counts.entry(sname).or_insert(0) += 1;
                            }
                        }
                        for s in &shard_specs {
                            if let Some(c) = counts.get(s.name.as_str()) {
                                let mut dd = crate::diag::Diags::default();
                                let mut su = script_unit(app, &gen_dir, s, true, dynamic_bounds, test_consts.as_ref(), &mut dd).map_err(fail)?;
                                let deps = codegen::script_deps(app, s);
                                let sb = if dynamic_bounds { bounds_env_for(&deps) } else { String::new() };
                                attach_shared(&mut su, &shared_deps);
                                let skey = unit_key(&su, "stest", &rt, &app.root, opts.release);
                                stamp_script_marker(&skey, &pass_file_name(pg_stamp.as_deref(), &sb), &c.to_string());
                                stamp_script_marker(&skey, "whole", key);
                            }
                        }
                    }
                }
                return Ok((b.cached, false, passed, names));
            }
            // Multi-script shard: narrow to 1 script when the filter names it specifically.
            let targets = scripts_to_run(shard, &tp.script_keys, |sk| &sk.name, name_filter.as_deref());
            let mut cached_passed = 0usize;
            let mut to_run: Vec<&ScriptTestKey<'_>> = Vec::new();
            for item in &targets {
                if name_filter.is_none()
                    && !opts.fresh
                    && let Some(n) =
                        std::fs::read_to_string(script_pass_file(&item.key, pg_stamp.as_deref(), item.bounds)).ok().and_then(|t| t.trim().parse::<usize>().ok())
                {
                    cached_passed += n;
                } else {
                    to_run.push(item);
                }
            }
            if to_run.is_empty() {
                return Ok((true, true, cached_passed, Vec::new()));
            }
            if shard == "helpers" || to_run.len() <= PER_SCRIPT_MAX {
                // Fast incremental path: compile and run ONLY the 1..=3 changed script(s)
                // (or every `helpers/*_test.rs` file independently so one broken file never blocks others).
                // First check each script's content-addressed `whole` pointer (O(1), zero codegen);
                // only fall back to computing the whole-shard key if no pointer is recorded yet.
                let need_fallback_whole = shard != "helpers"
                    && !opts.fresh
                    && to_run.iter().any(|sk| !cache_dir().join("art").join(&sk.key).join("ok").exists() && cached_script_whole_bin(&sk.key).is_none());
                let fallback_whole: Option<(String, PathBuf)> = if need_fallback_whole {
                    let mut d = crate::diag::Diags::default();
                    let code = codegen::shard_code_for(app, shard, true, dynamic_bounds, &mut d);
                    let src = gen_dir.join(format!("{}.rs", codegen::shard_crate(shard)));
                    let sum = code_sum(&code, &app.root);
                    let shard_specs: Vec<&crate::spec::Spec> = app.specs.iter().filter(|s| s.shard == shard).collect();
                    let files: Vec<(PathBuf, Vec<u8>)> = shard_specs.iter().map(|s| (s.dir.join("body.rs"), s.body.clone().into_bytes())).collect();
                    let mut whole = Unit { name: codegen::shard_crate(shard), src, code, sum, files, externs: Vec::new(), dep_keys: String::new() };
                    attach_shared(&mut whole, &shared_deps);
                    let wkey = unit_key(&whole, "test", &rt, &app.root, opts.release);
                    let wdir = cache_dir().join("art").join(&wkey);
                    (wdir.join("ok").exists() && wdir.join("tests").exists()).then(|| (wkey, wdir.join("tests")))
                } else {
                    None
                };
                let run_one = |sk: &&ScriptTestKey<'_>| -> Result<(bool, usize, Vec<String>), ShardFail> {
                    let (sname, su, skey, sb) = (sk.name.as_str(), sk.unit, sk.key.as_str(), sk.bounds);
                    if !opts.fresh && !cache_dir().join("art").join(skey).join("ok").exists() {
                        let resolved =
                            cached_script_whole_bin(skey).map(|p| (None, p)).or_else(|| fallback_whole.as_ref().map(|(k, p)| (Some(k.as_str()), p.clone())));
                        if let Some((stamp_wkey, wbin)) = resolved {
                            let scoped = match name_filter.as_deref() {
                                Some(f) if f.contains("::") => f.to_string(),
                                Some(f) if f == sname => format!("{sname}::tests::"),
                                Some(f) => f.to_string(),
                                None => format!("{sname}::tests::"),
                            };
                            let (p, names) = run_test_binary(&wbin, &app.root, shard, postgres, &[&scoped], sb, true)?;
                            if name_filter.is_none() {
                                stamp_script_marker(skey, &pass_file_name(pg_stamp.as_deref(), sb), &p.to_string());
                            }
                            if let Some(wkey) = stamp_wkey {
                                stamp_script_marker(skey, "whole", wkey);
                            }
                            return Ok((true, p, names));
                        }
                    }
                    let owned;
                    let compile_unit = match (sk.test_consts_watch, &test_consts) {
                        (Some(need_watch), Some(tc)) => {
                            let consts = tc.code(need_watch);
                            let mut full = String::with_capacity(su.code.len() + consts.len());
                            full.push_str(&su.code);
                            full.push_str(consts);
                            owned = Unit {
                                name: su.name.clone(),
                                src: su.src.clone(),
                                code: full,
                                sum: su.sum.clone(),
                                files: su.files.clone(),
                                externs: su.externs.clone(),
                                dep_keys: su.dep_keys.clone(),
                            };
                            &owned
                        }
                        _ => su,
                    };
                    let b = compile_keyed(compile_unit, skey, "stest", &rt, &app.root, opts.release, opts.fresh).map_err(|msg| ShardFail {
                        msg,
                        rejected: true,
                        passed: Vec::new(),
                        failed: Vec::new(),
                    })?;
                    let (p, names) = run_test_binary(&b.dir.join("tests"), &app.root, shard, postgres, name_filter.as_deref().as_slice(), sb, true)?;
                    if name_filter.is_none() {
                        let _ = std::fs::write(script_pass_file(skey, pg_stamp.as_deref(), sb), p.to_string());
                    }
                    Ok((b.cached, p, names))
                };
                let sub: Vec<_> = if serial_tests { to_run.iter().map(run_one).collect() } else { parallel(&to_run, run_one) };
                let mut all_cached = true;
                let mut total = cached_passed;
                let mut all_names = Vec::new();
                let mut first_err: Option<ShardFail> = None;
                for r in sub {
                    match r {
                        Ok((c, p, names)) => {
                            all_cached &= c;
                            total += p;
                            all_names.extend(names);
                        }
                        Err(e) => {
                            if let Some(prev) = &mut first_err {
                                prev.msg.push('\n');
                                prev.msg.push_str(&e.msg);
                                prev.rejected |= e.rejected;
                                prev.passed.extend(e.passed);
                                prev.failed.extend(e.failed);
                            } else {
                                first_err = Some(e);
                            }
                        }
                    }
                }
                if let Some(e) = first_err {
                    return Err(e);
                }
                return Ok((all_cached, false, total, all_names));
            }
            // Batch path (> 3 scripts uncached, e.g. cold test of a 25-script shard): compile
            // the whole shard once, run it once, and stamp every script's pass file for future edits.
            // When only some of its scripts were asked for, their tests are the ones it runs.
            let part = opts.only.as_ref().is_some_and(|o| !o.contains(shard));
            let of_part: Vec<String> = to_run.iter().filter(|_| part).map(|sk| format!("{}::tests::", sk.name)).collect();
            let mut d = crate::diag::Diags::default();
            let code = codegen::shard_code_for(app, shard, true, dynamic_bounds, &mut d);
            let src = gen_dir.join(format!("{}.rs", codegen::shard_crate(shard)));
            let sum = keep_source(&src, &code, &app.root, BUILD).map_err(fail)?;
            let shard_specs: Vec<&crate::spec::Spec> = app.specs.iter().filter(|s| s.shard == shard).collect();
            let shard_bounds = if dynamic_bounds { bounds_env_for(&shard_specs) } else { String::new() };
            let files: Vec<(PathBuf, Vec<u8>)> = shard_specs.iter().map(|s| (s.dir.join("body.rs"), s.body.clone().into_bytes())).collect();
            let mut whole = Unit { name: codegen::shard_crate(shard), src, code, sum, files, externs: Vec::new(), dep_keys: String::new() };
            attach_shared(&mut whole, &shared_deps);
            let key = unit_key(&whole, "test", &rt, &app.root, opts.release);
            let workers = (available_cpus() / plans.iter().filter(|p| p.script_keys.len() >= 10).count().max(1)).min(shard_specs.len() / 5);
            // The final artifact is still the whole shard's binary. Check its
            // normal key before building any intermediate libraries.
            let runner = if workers > 1
                && !opts.fresh
                && !opts.release
                && !serial_tests
                && shared_deps.is_empty()
                && shard_specs.iter().all(|s| s.form.is_none())
                && !cache_dir().join("art").join(&key).join("ok").exists()
            {
                split_tests(app, &rt, shard, &shard_specs, &whole, workers)
            } else {
                None
            };
            let b = compile_keyed_cgu(runner.as_ref().unwrap_or(&whole), &key, "test", &rt, &app.root, opts.release, opts.fresh, batch_test_cgu)
                .map_err(|msg| ShardFail { msg, rejected: true, passed: Vec::new(), failed: Vec::new() })?;
            if name_filter.is_none()
                && !part
                && !opts.fresh
                && let Some(n) = std::fs::read_to_string(pass_file(&b, &shard_bounds)).ok().and_then(|t| t.trim().parse().ok())
            {
                return Ok((b.cached, true, n, Vec::new()));
            }
            let filters: Vec<&str> = of_part.iter().map(String::as_str).chain(name_filter.as_deref()).collect();
            let (mut passed, names) = run_test_binary(&b.dir.join("tests"), &app.root, shard, postgres, &filters, &shard_bounds, false)?;
            if part {
                passed += cached_passed;
            }
            if name_filter.is_none() {
                if !part {
                    let _ = std::fs::write(pass_file(&b, &shard_bounds), passed.to_string());
                }
                let mut counts: std::collections::HashMap<&str, usize> = std::collections::HashMap::new();
                for n in &names {
                    if let Some(sname) = n.split("::").next() {
                        *counts.entry(sname).or_insert(0) += 1;
                    }
                }
                for sk in &tp.script_keys {
                    if let Some(c) = counts.get(sk.name.as_str()) {
                        stamp_script_marker(&sk.key, &pass_file_name(pg_stamp.as_deref(), sk.bounds), &c.to_string());
                        stamp_script_marker(&sk.key, "whole", &key);
                    }
                }
            }
            Ok((b.cached, false, passed, names))
        };
        let results: Vec<_> = if serial_tests { plans.iter().map(run_plans).collect() } else { parallel(&plans, run_plans) };
        let mut errors = Vec::new();
        for (sg, r) in selected.iter().zip(results) {
            let shard = sg.shard.clone();
            match r {
                Ok((cached, pass_cached, passed, names)) => {
                    detail.tests.push(ShardTests { shard, remembered: pass_cached, passed: names, failed: Vec::new() });
                    if cached {
                        report.cached += 1
                    } else {
                        report.built += 1
                    }
                    if pass_cached {
                        report.tests_cached += 1
                    } else {
                        report.tests_run += 1
                    }
                    report.tests_passed += passed;
                }
                Err(e) => {
                    match e.rejected {
                        true => detail.rejected.push((shard, e.msg.clone())),
                        false if !e.failed.is_empty() => detail.tests.push(ShardTests { shard, remembered: false, passed: e.passed, failed: e.failed }),
                        false => {}
                    }
                    errors.push(e.msg)
                }
            }
        }
        if !errors.is_empty() {
            return Err(errors.join("\n"));
        }
        if report.tests_passed == 0
            && !selected.is_empty()
            && let Some(f) = &opts.filter
        {
            return Err(format!(
                "no test matches `{f}`.\n  A filter is a shard (`kumi test {0}`), a script (`kumi test {0}/<script>`), or part of a test name.\n  Test names look like `<script>::tests::example_1_<example name>` and `<script>::tests::property_random_inputs`.",
                all_shard_names.first().copied().unwrap_or("shard")
            ));
        }
        return Ok(report);
    }

    // Read static files once up front when we have a whole app (for main-meta cache check and main build).
    let mut main_files = Vec::new();
    if !partial {
        for (_, path, _) in &app.statics {
            if !main_files.iter().any(|(p, _)| p == path) {
                main_files.push((path.clone(), std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?));
            }
        }
    }
    let main_meta_cached = if mode == Mode::Check && !partial && !opts.fresh {
        let probe = Unit {
            name: app.name.clone(),
            src: main_src.clone(),
            code: main_code.clone(),
            sum: main_sum.clone(),
            files: main_files.clone(),
            externs: Vec::new(),
            dep_keys: String::new(),
        };
        cache_dir().join("art").join(unit_key(&probe, "main-meta", &rt, &app.root, opts.release)).join("ok").exists()
    } else {
        false
    };

    // Cold release build fast path for small/medium apps (<= 32 scripts): when no shard `.rlib`
    // is cached yet, compile all shards inline with `main` in one `rustc --crate-type=bin` pass
    // (`codegen-units=8`, zero `.rlib` serialization/deserialization, and overlapping LLVM codegen
    // across every script + `main`). Deterministic shard keys are still recorded in `report.artifacts`
    // so release manifests and `kumi release diff` / `rollback` stay identical.
    if mode == Mode::Build && opts.release && !partial && !shard_gens.is_empty() && app.specs.len() <= 32 {
        let shard_keys: Vec<(String, String)> =
            shard_gens.iter().filter_map(|sg| sg.whole.as_ref().map(|u| (u.name.clone(), unit_key(u, "lib", &rt, &app.root, true)))).collect();
        let all_uncached = opts.fresh || shard_keys.iter().all(|(_, k)| !cache_dir().join("art").join(k).join("ok").exists());
        if all_uncached && shard_keys.len() == shard_gens.len() {
            let shard_names: Vec<String> = shard_gens.iter().map(|sg| sg.shard.clone()).collect();
            let shard_modules: Vec<(String, String)> =
                shard_gens.iter().map(|sg| (sg.shard.clone(), codegen::strip_shard_header(&sg.whole.as_ref().unwrap().code).to_string())).collect();
            let whole_code = codegen::whole_app_rs(app, &shard_names, &shard_modules, &main_code);
            let whole_src = gen_dir.join(format!("{}_release.rs", app.name));
            let whole_sum = code_sum(&whole_code, &app.root);
            let mut whole_files = main_files.clone();
            for sg in &shard_gens {
                if let Some(u) = &sg.whole {
                    whole_files.extend(u.files.iter().cloned());
                }
            }
            let mut whole_externs = Vec::new();
            let mut whole_dep_keys = String::new();
            for d in &shared_deps {
                whole_externs.push((d.name.clone(), d.rlib.clone()));
                whole_dep_keys.push_str(&d.key);
            }
            let one_bin = Unit {
                name: app.name.clone(),
                src: whole_src,
                code: whole_code,
                sum: whole_sum,
                files: whole_files,
                externs: whole_externs,
                dep_keys: whole_dep_keys,
            };
            let one_key = unit_key(&one_bin, "main", &rt, &app.root, true);
            let b = compile_keyed_cgu(&one_bin, &one_key, "main", &rt, &app.root, true, opts.fresh, Some(8))?;
            if b.cached {
                report.cached += 1;
            } else {
                report.built += 1;
            }
            for (uname, skey) in shard_keys {
                report.artifacts.push((uname, skey));
            }
            report.artifacts.push((app.name.clone(), key_name(&b.dir)));
            let out_dir = app.root.join(".kumi").join("release");
            std::fs::create_dir_all(&out_dir).map_err(|e| e.to_string())?;
            let dest = out_dir.join(&app.name);
            let made = b.dir.join("app");
            let stamp = |p: &Path| std::fs::metadata(p).ok().and_then(|m| Some((m.len(), m.modified().ok()?)));
            if stamp(&made).is_none() || stamp(&made) != stamp(&dest) {
                let part = out_dir.join(format!(".{}.{}", app.name, std::process::id()));
                let copied = std::fs::copy(&made, &part).and_then(|_| {
                    if let Some((_, at)) = stamp(&made) {
                        std::fs::OpenOptions::new().write(true).open(&part)?.set_modified(at)?;
                    }
                    std::fs::rename(&part, &dest)
                });
                if let Err(e) = copied {
                    let _ = std::fs::remove_file(&part);
                    return Err(format!("{}: {e}", dest.display()));
                }
            }
            report.binary = Some(dest);
            return Ok(report);
        }
    }

    type ShardArtifact = (String, PathBuf, String);
    let batch_shard_cgu = if shard_gens.len() >= 4 {
        Some(2)
    } else if opts.release {
        Some(4)
    } else {
        None
    };
    let results = parallel(&shard_gens, |sg| -> Result<(bool, Option<ShardArtifact>), String> {
        if let Some(u) = &sg.whole {
            let key = unit_key(u, kind, &rt, &app.root, opts.release);
            let b = compile_keyed_cgu(u, &key, kind, &rt, &app.root, opts.release, opts.fresh, batch_shard_cgu)?;
            if mode == Mode::Check && sg.scripts.is_empty() {
                // When `--fresh` compiled a multi-script shard whole, stamp per-script `smeta`
                // markers in memory so the next 1-script edit only checks the edited script.
                let shard_specs: Vec<&crate::spec::Spec> = app.specs.iter().filter(|s| s.shard == sg.shard).collect();
                if shard_specs.len() > 1 {
                    for s in shard_specs {
                        let mut dd = crate::diag::Diags::default();
                        let code = codegen::script_root_for(app, s, false, dynamic_bounds, &mut dd);
                        let name = format!("s_{}_{}", codegen::shard_crate(&s.shard), s.name);
                        let src = gen_dir.join(format!("{name}_c.rs"));
                        let sum = code_sum(&code, &app.root);
                        let deps = codegen::script_deps(app, s);
                        let files: Vec<(PathBuf, Vec<u8>)> = deps.into_iter().map(|dep| (dep.dir.join("body.rs"), dep.body.clone().into_bytes())).collect();
                        let mut su = Unit { name, src, code, sum, files, externs: Vec::new(), dep_keys: String::new() };
                        attach_shared(&mut su, &shared_deps);
                        let skey = unit_key(&su, "smeta", &rt, &app.root, opts.release);
                        stamp_script_marker(&skey, "checked", "");
                    }
                }
            }
            let file = if mode == Mode::Check { format!("lib{}.rmeta", u.name) } else { format!("lib{}.rlib", u.name) };
            return Ok((b.cached, Some((u.name.clone(), b.dir.join(file), key_name(&b.dir)))));
        }
        // Multi-script shard in Mode::Check: per-script fast path when nothing needs the shard as
        // a whole: main-meta is already cached, or main is not checked in this run.
        let skeys: Vec<(&Unit, String)> = sg.scripts.iter().map(|sc| (&sc.unit, unit_key(&sc.unit, "smeta", &rt, &app.root, opts.release))).collect();
        if main_meta_cached || partial {
            let uncached: Vec<&(&Unit, String)> = skeys.iter().filter(|(_, k)| opts.fresh || !script_check_cached(k)).collect();
            if uncached.is_empty() {
                return Ok((true, None));
            }
            if uncached.len() <= PER_SCRIPT_MAX {
                let sub = parallel(&uncached, |(su, k)| compile_keyed(su, k, "smeta", &rt, &app.root, opts.release, opts.fresh));
                let mut all_cached = true;
                let mut errs = Vec::new();
                for r in sub {
                    match r {
                        Ok(b) => all_cached &= b.cached,
                        Err(e) => errs.push(e),
                    }
                }
                if !errs.is_empty() {
                    return Err(errs.join("\n"));
                }
                return Ok((all_cached, None));
            }
        }
        // Compile whole shard (cold check or main-meta changed), then stamp each script's smeta marker.
        let mut d = crate::diag::Diags::default();
        let code = codegen::shard_code_for(app, &sg.shard, false, dynamic_bounds, &mut d);
        let src = gen_dir.join(format!("{}.rs", codegen::shard_crate(&sg.shard)));
        let sum = keep_source(&src, &code, &app.root, BUILD)?;
        let shard_specs: Vec<&crate::spec::Spec> = app.specs.iter().filter(|s| s.shard == sg.shard).collect();
        let files: Vec<(PathBuf, Vec<u8>)> = shard_specs.iter().map(|s| (s.dir.join("body.rs"), s.body.clone().into_bytes())).collect();
        let mut whole = Unit { name: codegen::shard_crate(&sg.shard), src, code, sum, files, externs: Vec::new(), dep_keys: String::new() };
        attach_shared(&mut whole, &shared_deps);
        let wkey = unit_key(&whole, "meta", &rt, &app.root, opts.release);
        let b = compile_keyed_cgu(&whole, &wkey, "meta", &rt, &app.root, opts.release, opts.fresh, batch_shard_cgu)?;
        for (_, k) in &skeys {
            stamp_script_marker(k, "checked", "");
        }
        let file = format!("lib{}.rmeta", whole.name);
        Ok((b.cached, Some((whole.name, b.dir.join(file), key_name(&b.dir)))))
    });
    let mut errors = Vec::new();
    let mut externs = Vec::new();
    let mut dep_keys = String::new();
    for (sg, r) in shard_gens.iter().zip(results) {
        match r {
            Ok((cached, ext)) => {
                if cached {
                    report.cached += 1
                } else {
                    report.built += 1
                }
                if let Some((uname, path, key)) = ext {
                    externs.push((uname.clone(), path));
                    dep_keys.push_str(&key);
                    report.artifacts.push((uname, key));
                }
            }
            Err(e) => {
                detail.rejected.push((sg.shard.clone(), e.clone()));
                errors.push(e)
            }
        }
    }
    if !errors.is_empty() {
        return Err(errors.join("\n"));
    }
    // Without every shard there is no routing table to check: the shards that could be
    // compiled were, and that is all this run can say.
    if partial {
        return Ok(report);
    }
    for d in &shared_deps {
        externs.push((d.name.clone(), d.rlib.clone()));
        dep_keys.push_str(&d.key);
    }
    // The routing table type-checks against signatures that codegen fixes, so in check mode
    // it only needs redoing when main.rs itself changes.
    if mode == Mode::Check {
        dep_keys.clear();
    }
    let main = Unit { name: app.name.clone(), src: main_src, code: main_code, sum: main_sum, files: main_files, externs, dep_keys };
    let b = compile(&main, if mode == Mode::Check { "main-meta" } else { "main" }, &rt, &app.root, opts.release, opts.fresh)?;
    if b.cached {
        report.cached += 1
    } else {
        report.built += 1
    }
    report.artifacts.push((app.name.clone(), key_name(&b.dir)));
    if mode == Mode::Build {
        let out_dir = app.root.join(".kumi").join(if opts.release { "release" } else { "dev" });
        std::fs::create_dir_all(&out_dir).map_err(|e| e.to_string())?;
        let dest = out_dir.join(&app.name);
        // A copy, not a link into the cache: a tool that changes the binary where it lies
        // (strip, a packer) must not change what the cache holds under this key. The copy
        // carries the artifact's time, so an untouched one is recognised and not copied again.
        let made = b.dir.join("app");
        let stamp = |p: &Path| std::fs::metadata(p).ok().and_then(|m| Some((m.len(), m.modified().ok()?)));
        if stamp(&made).is_none() || stamp(&made) != stamp(&dest) {
            // Copied next to its place and moved there, so the binary is never half written.
            let part = out_dir.join(format!(".{}.{}", app.name, std::process::id()));
            let copied = std::fs::copy(&made, &part).and_then(|_| {
                if let Some((_, at)) = stamp(&made) {
                    std::fs::OpenOptions::new().write(true).open(&part)?.set_modified(at)?;
                }
                std::fs::rename(&part, &dest)
            });
            if let Err(e) = copied {
                let _ = std::fs::remove_file(&part);
                return Err(format!("{}: {e}", dest.display()));
            }
        }
        if !opts.release {
            // The executable keeps the cache artifact's timestamp, even on a no-op rebuild.
            // Date this checkout's successful build separately, from before compilation so
            // an edit while rustc ran still counts. Never touch the shared artifact.
            let mark = dev_build_stamp(&app.root, &app.name);
            let part = mark.with_extension(format!("built.{}", std::process::id()));
            let file = std::fs::File::create_new(&part).map_err(|e| format!("{}: {e}", part.display()))?;
            if let Err(e) = file.set_modified(started).and_then(|_| std::fs::rename(&part, &mark)) {
                let _ = std::fs::remove_file(&part);
                return Err(format!("{}: {e}", mark.display()));
            }
        }
        report.binary = Some(dest);
    }
    Ok(report)
}

/// The dev directory contains just the executable, including during cached rebuilds.
pub fn dev_build_stamp(root: &Path, name: &str) -> PathBuf {
    root.join(".kumi").join(format!("dev.{name}.built"))
}

/// How one shard's tests came to nothing.
struct ShardFail {
    msg: String,
    /// The compiler did not accept the shard (or could not be run).
    rejected: bool,
    passed: Vec<String>,
    failed: Vec<String>,
}

/// Build one program per shard from `programs` (the shard, its source) and run each: what
/// they print, in the same order. For `kumi engines`.
pub fn run_programs(app: &App, programs: &[(String, String)], fresh: bool) -> Result<Vec<String>, String> {
    let tc = toolchain(&app.root)?;
    let rt = runtime(false, true, app_uses_fts5(app), &tc, &mut Report::default())?;
    let gen_dir = app.root.join(".kumi").join("gen");
    std::fs::create_dir_all(&gen_dir).map_err(|e| e.to_string())?;
    let (shared_deps, _, _) = compile_shared(app, &gen_dir, &rt, false, fresh, None)?;
    let units: Vec<Unit> = programs
        .iter()
        .map(|(shard, code)| {
            let shard_specs: Vec<&crate::spec::Spec> = app.specs.iter().filter(|s| &s.shard == shard).collect();
            let files: Vec<(PathBuf, Vec<u8>)> = shard_specs.iter().map(|s| (s.dir.join("body.rs"), s.body.clone().into_bytes())).collect();
            let mut u = Unit {
                name: format!("trace_{shard}"),
                src: gen_dir.join(format!("trace_{shard}.rs")),
                code: code.clone(),
                sum: code_sum(code, &app.root),
                files,
                externs: Vec::new(),
                dep_keys: String::new(),
            };
            attach_shared(&mut u, &shared_deps);
            u
        })
        .collect();
    let pg_env = if app.database == crate::spec::Database::Postgres { crate::pg::test_env()? } else { Vec::new() };
    parallel(&units, |u| -> Result<String, String> {
        let b = compile(u, "trace", &rt, &app.root, false, fresh)?;
        let out = Command::new(b.dir.join("trace"))
            .current_dir(&app.root)
            .envs(pg_env.iter().map(|(k, v)| (k, v)))
            .output()
            .map_err(|e| format!("cannot run {}: {e}", u.name))?;
        if !out.status.success() {
            return Err(format!("`{}` stopped: {}", u.name, String::from_utf8_lossy(&out.stderr)));
        }
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    })
    .into_iter()
    .collect()
}

/// From libtest output keep the failure reports and the summary, not the list of passes.
fn list_unfinished_tests(bin: &Path, app_root: &Path, name_filters: &[&str], passed: &[String], failed: &[String]) -> Vec<String> {
    let mut cmd = Command::new(bin);
    cmd.args(["--list", "--format=terse"]).args(name_filters);
    let Ok(out) = cmd.current_dir(app_root).output() else {
        return Vec::new();
    };
    if !out.status.success() {
        return Vec::new();
    }
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|l| l.strip_suffix(": test"))
        .filter(|name| !passed.iter().any(|p| p == name) && !failed.iter().any(|f| f == name))
        .map(str::to_string)
        .collect()
}

fn describe_exit_status(status: std::process::ExitStatus) -> String {
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;
        if let Some(sig) = status.signal() {
            let note = match sig {
                9 => "SIGKILL — often out of memory or an unbounded range/allocation in a property test",
                6 => "SIGABRT — process aborted (panic during unwind, double panic, or allocation abort)",
                11 => "SIGSEGV — segmentation fault or stack overflow",
                15 => "SIGTERM — terminated externally",
                _ => "terminated by signal",
            };
            return format!("killed by signal {sig} ({note})");
        }
    }
    match status.code() {
        Some(code) => format!("exited with status {code} before finishing"),
        None => "terminated abnormally before finishing".to_string(),
    }
}

fn format_crash_failure(shard: &str, status: std::process::ExitStatus, raw_output: &str, unfinished: &[String]) -> String {
    let mut msg = format!("tests failed in shard `{shard}`: test binary {}.\n", describe_exit_status(status));
    if !unfinished.is_empty() {
        let shown: Vec<&str> = unfinished.iter().take(12).map(String::as_str).collect();
        let more = if unfinished.len() > shown.len() { format!(" (+{} more)", unfinished.len() - shown.len()) } else { String::new() };
        msg.push_str(&format!("  tests that did not finish: {}{more}\n", shown.join(", ")));
    }
    let trimmed = raw_output.trim();
    if !trimmed.is_empty() {
        let tail: Vec<&str> = trimmed.lines().rev().take(40).collect::<Vec<_>>().into_iter().rev().collect();
        msg.push_str("  output before termination:\n");
        for line in tail {
            msg.push_str("    ");
            msg.push_str(line);
            msg.push('\n');
        }
    }
    msg.push_str(&format!(
        "  fix: run one test at a time (`kumi test {shard}/<script>`) and check [input] bounds (e.g. an unbounded `int` used as a loop count or range)\n"
    ));
    msg
}

fn failures_only(text: &str) -> String {
    let mut out = String::new();
    let mut keep = false;
    for line in text.lines() {
        if line.starts_with("failures:") || line.starts_with("---- ") {
            keep = true;
        }
        if line.starts_with("test result:") {
            keep = true;
        }
        // Where the panic sits in generated code helps nobody; the message names the spec.
        if line.starts_with("thread '") || line.starts_with("note: run with `RUST_BACKTRACE") {
            continue;
        }
        if keep {
            out.push_str(line);
            out.push('\n');
        }
    }
    if out.is_empty() { text.to_string() } else { out }
}

/// What the compiler said, without its warnings that `run` does not use its `cx` or its `input`:
/// every script has both, whether it needs them or not, so there is nothing to mend. Any other
/// unused variable is a slip of the pen and is still reported.
fn without_run_params(stderr: &str) -> String {
    if !stderr.contains("warning: unused variable: `") {
        return stderr.to_string();
    }
    let mut dropped = 0usize;
    let mut blocks: Vec<&str> = Vec::new();
    for block in stderr.split_inclusive("\n\n") {
        let of_run = block.starts_with("warning: unused variable: `")
            && block.lines().any(|l| l.split_once('|').is_some_and(|(_, code)| code.trim_start().starts_with("pub fn run(")));
        match of_run {
            true => dropped += 1,
            false => blocks.push(block),
        }
    }
    if dropped == 0 {
        return stderr.to_string();
    }
    let mut out = String::new();
    for block in blocks {
        // `warning: 3 warnings emitted`, or `error: aborting due to 1 previous error; 3 warnings emitted`.
        let (head, count) = match block.trim_end().strip_suffix(" warnings emitted").or(block.trim_end().strip_suffix(" warning emitted")) {
            Some(head) => head.rsplit_once(' ').and_then(|(h, n)| Some((h, n.parse::<usize>().ok()?))).unwrap_or((block, 0)),
            None => (block, 0),
        };
        match count.saturating_sub(dropped) {
            _ if count == 0 => out.push_str(block),
            0 if head == "warning:" => {}
            0 => out.push_str(&format!("{}\n\n", head.trim_end_matches(';'))),
            n => out.push_str(&format!("{head} {n} warning{} emitted\n\n", if n == 1 { "" } else { "s" })),
        }
    }
    out
}

/// The failed tests once more, one line each: its name and the first line of what it said.
/// A run whose output is cut to its last lines (`kumi test | tail`) still says what failed.
fn in_short(failures: &str) -> String {
    let mut lines: Vec<String> = Vec::new();
    let mut name: Option<&str> = None;
    for line in failures.lines() {
        if let Some(n) = line.strip_prefix("---- ").and_then(|l| l.strip_suffix(" stdout ----")) {
            name = Some(n);
        } else if let (Some(n), false) = (name, line.trim().is_empty()) {
            let said: String = line.trim().chars().take(400).collect();
            lines.push(format!("  {n}: {said}"));
            name = None;
        }
    }
    if lines.is_empty() {
        return String::new();
    }
    format!("in short ({} failed; the whole of each is above):\n{}\n", lines.len(), lines.join("\n"))
}

/// Delete this app's `.kumi` folder and every cached artifact (the SQLite build stays).
/// Renames each cache folder aside before deleting so concurrent commands never see half-deleted state.
pub fn clean(root: Option<&Path>) -> Result<(), String> {
    if let Some(r) = root {
        let _ = std::fs::remove_dir_all(r.join(".kumi"));
    }
    let base = cache_dir();
    for folder in ["art", "rt", "toolchain"] {
        let dir = base.join(folder);
        let prefix = format!("{folder}.deleting.");
        if dir.exists() {
            let trash = base.join(format!("{prefix}{}.{}", std::process::id(), kumi_rt::run::now_ms()));
            let target = if std::fs::rename(&dir, &trash).is_ok() { trash } else { dir };
            std::fs::remove_dir_all(&target).map_err(|e| e.to_string())?;
        }
        for entry in std::fs::read_dir(&base).into_iter().flatten().flatten() {
            if entry.file_name().to_string_lossy().starts_with(&prefix) {
                let _ = std::fs::remove_dir_all(entry.path());
            }
        }
    }
    Ok(())
}

/// Remove compiled artifacts in `~/.cache/kumi/art`, optionally only entries older than `older_than`.
/// Returns how many entries were removed.
pub fn clean_art(older_than: Option<std::time::Duration>) -> Result<usize, String> {
    clean_art_in(&cache_dir().join("art"), older_than)
}

fn clean_art_in(art: &Path, older_than: Option<std::time::Duration>) -> Result<usize, String> {
    if !art.is_dir() {
        return Ok(0);
    }
    let now = std::time::SystemTime::now();
    let mut removed = 0usize;
    for e in std::fs::read_dir(art).map_err(|e| e.to_string())?.flatten() {
        let name = e.file_name();
        let name_s = name.to_string_lossy();
        if name_s.ends_with(".lock") {
            continue;
        }
        let path = e.path();
        if let Some(min_age) = older_than {
            let age = e.metadata().and_then(|m| m.modified()).ok().and_then(|t| now.duration_since(t).ok()).unwrap_or_default();
            if age < min_age {
                continue;
            }
        }
        if art.join(format!("{name_s}.lock")).exists() {
            continue;
        }
        let ok = if path.is_dir() { std::fs::remove_dir_all(&path).is_ok() } else { std::fs::remove_file(&path).is_ok() };
        if ok {
            removed += 1;
        }
    }
    Ok(removed)
}

/// Default minimum free disk space in MiB required before starting `kumi test` or `kumi build`
/// (`KUMI_MIN_FREE_MB`, `0` disables the check).
const DEFAULT_MIN_FREE_MB: u64 = 512;

fn min_free_bytes() -> u64 {
    let mb = kumi_rt::run::env_kumi("KUMI_MIN_FREE_MB").and_then(|v| v.trim().parse::<u64>().ok()).unwrap_or(DEFAULT_MIN_FREE_MB);
    mb.saturating_mul(1024 * 1024)
}

/// Check free disk space on the cache and project filesystems before starting a build or test run.
/// If space is low, runs an immediate LRU sweep of `~/.cache/kumi/art` first before refusing.
///
/// Deduplicates filesystems sharing the same device id and keeps a short-lived (30s) per-device
/// reading in `<cache>/disk-free-<dev>` when free space is comfortably above `floor` (+256 MiB),
/// avoiding spawning `df -Pk` on every edit-loop invocation while still failing immediately if
/// `KUMI_MIN_FREE_MB` exceeds the cached headroom.
pub fn check_disk_space(root: &Path) -> Result<(), String> {
    let floor = min_free_bytes();
    if floor == 0 {
        return Ok(());
    }
    let cache = cache_dir();
    let dev_of = |p: &Path| -> Option<u64> {
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            let mut cur = p;
            loop {
                if let Ok(m) = std::fs::metadata(cur) {
                    return Some(m.dev());
                }
                cur = cur.parent()?;
            }
        }
        #[cfg(not(unix))]
        {
            let _ = p;
            None
        }
    };
    let now_secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
    let cushion = floor.saturating_add(256 * 1024 * 1024);
    let read_cached = |dev: Option<u64>| -> Option<u64> {
        let dev = dev?;
        let text = std::fs::read_to_string(cache.join(format!("disk-free-{dev}"))).ok()?;
        let (ts_s, free_s) = text.trim().split_once(' ')?;
        let ts: u64 = ts_s.parse().ok()?;
        let free: u64 = free_s.parse().ok()?;
        (now_secs.saturating_sub(ts) <= 30 && free >= cushion).then_some(free)
    };
    let write_cached = |dev: Option<u64>, free: u64| {
        if let Some(dev) = dev {
            let path = cache.join(format!("disk-free-{dev}"));
            let part = cache.join(format!(".disk-free-{dev}.{}", std::process::id()));
            if std::fs::write(&part, format!("{now_secs} {free}\n")).is_ok() && std::fs::rename(&part, &path).is_err() {
                let _ = std::fs::remove_file(&part);
            }
        }
    };
    let cache_dev = dev_of(&cache);
    let root_dev = dev_of(root);
    let mut targets: Vec<(&str, &Path, Option<u64>)> = vec![("cache", cache.as_path(), cache_dev)];
    if cache_dev.is_none() || root_dev != cache_dev {
        targets.push(("project", root, root_dev));
    }
    let mut low: Vec<(&str, &Path, Option<u64>)> = Vec::new();
    for (label, path, dev) in &targets {
        if read_cached(*dev).is_some() {
            continue;
        }
        if let Some(free) = kumi_rt::files::disk_free(path) {
            write_cached(*dev, free);
            if free < floor {
                low.push((label, path, *dev));
            }
        }
    }
    if low.is_empty() {
        return Ok(());
    }
    // Attempt immediate LRU cache reclaim before refusing.
    let cap = cache_max_bytes();
    if cap > 0 {
        prune_art_by_size(&cache.join("art"), cap, 60);
    }
    for (label, path, dev) in low {
        if let Some(free) = kumi_rt::files::disk_free(path) {
            write_cached(dev, free);
            if free < floor {
                let free_mb = free / (1024 * 1024);
                let floor_mb = floor / (1024 * 1024);
                return Err(format!(
                    "low disk space on {label} filesystem ({}): {free_mb} MiB free, need at least {floor_mb} MiB (KUMI_MIN_FREE_MB)\n  fix: run `kumi clean --art --older-than 1h` or `kumi clean --force` to reclaim cache space, free disk space, or lower KUMI_MIN_FREE_MB",
                    path.display()
                ));
            }
        }
    }
    Ok(())
}

/// Whether rustc incremental compilation state (`.kumi/incr`) is kept for dev/test builds.
/// Set `KUMI_INCREMENTAL=0` (or `false`/`off`/`no`) to skip `.kumi/incr` completely — useful
/// when many parallel agent worktrees share one `KUMI_CACHE` and want zero per-checkout scratch.
fn incremental_enabled() -> bool {
    !matches!(kumi_rt::run::env_kumi("KUMI_INCREMENTAL").as_deref(), Some("0" | "false" | "off" | "no"))
}

/// Default cap on `~/.cache/kumi/art` size in MiB (2 GiB). Override with `KUMI_CACHE_MAX_MB`
/// (`0` disables size-based eviction).
const DEFAULT_CACHE_MAX_MB: u64 = 2048;

fn cache_max_bytes() -> u64 {
    let mb = kumi_rt::run::env_kumi("KUMI_CACHE_MAX_MB").and_then(|v| v.trim().parse::<u64>().ok()).unwrap_or(DEFAULT_CACHE_MAX_MB);
    mb.saturating_mul(1024 * 1024)
}

fn entry_size(path: &Path) -> u64 {
    let Ok(meta) = std::fs::symlink_metadata(path) else { return 0 };
    if meta.is_file() {
        return meta.len();
    }
    if !meta.is_dir() {
        return 0;
    }
    let mut total = 0u64;
    for entry in std::fs::read_dir(path).into_iter().flatten().flatten() {
        let p = entry.path();
        if let Ok(m) = entry.metadata() {
            if m.is_file() {
                total = total.saturating_add(m.len());
            } else if m.is_dir() {
                total = total.saturating_add(entry_size(&p));
            }
        }
    }
    total
}

/// Evict least-recently-used entries in `art` when total size exceeds `max_bytes`, aiming for 80%
/// of the cap so consecutive compiles do not thrash. Skips in-flight `.tmp*` folders, `.lock` files,
/// locked keys, and entries touched within the last `min_age_secs` seconds.
fn prune_art_by_size(art: &Path, max_bytes: u64, min_age_secs: u64) {
    if max_bytes == 0 || !art.is_dir() {
        return;
    }
    let now = std::time::SystemTime::now();
    let mut entries: Vec<(std::time::SystemTime, u64, PathBuf)> = Vec::new();
    let mut total = 0u64;
    for e in std::fs::read_dir(art).into_iter().flatten().flatten() {
        let name = e.file_name();
        let name_s = name.to_string_lossy();
        if name_s.ends_with(".lock") || name_s.contains(".tmp") {
            continue;
        }
        let path = e.path();
        let mtime = e.metadata().and_then(|m| m.modified()).unwrap_or(std::time::UNIX_EPOCH);
        let size = entry_size(&path);
        total = total.saturating_add(size);
        entries.push((mtime, size, path));
    }
    if total <= max_bytes {
        return;
    }
    let target = max_bytes * 4 / 5;
    entries.sort_by_key(|(mtime, _, _)| *mtime);
    for (mtime, size, path) in entries {
        if total <= target {
            break;
        }
        let age = now.duration_since(mtime).map(|d| d.as_secs()).unwrap_or(0);
        if age < min_age_secs {
            continue;
        }
        if let Some(name) = path.file_name().and_then(|n| n.to_str())
            && art.join(format!("{name}.lock")).exists()
        {
            continue;
        }
        let removed = if path.is_dir() { std::fs::remove_dir_all(&path).is_ok() } else { std::fs::remove_file(&path).is_ok() };
        if removed {
            total = total.saturating_sub(size);
        }
    }
}

/// Periodically trim `~/.cache/kumi/art` by LRU size cap (`KUMI_CACHE_MAX_MB`, default 2 GiB,
/// checked at most every 5 minutes) and once a day drop artifacts unused for a week. When
/// `built > 0` (or incremental mode is disabled), drop stale incremental state in `.kumi/incr`
/// and trim older rustc incremental session directories to keep only the newest session per unit.
pub fn prune(root: &Path) {
    prune_after(root, 1);
}

pub fn prune_after(root: &Path, built: usize) {
    if built == 0 && incremental_enabled() {
        return;
    }
    let old = |p: &Path, secs: u64| std::fs::metadata(p).and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok()).is_some_and(|d| d.as_secs() > secs);
    let incr_root = root.join(".kumi").join("incr");
    if !incremental_enabled() {
        if incr_root.exists() {
            let _ = std::fs::remove_dir_all(&incr_root);
        }
    } else {
        for kind in std::fs::read_dir(&incr_root).into_iter().flatten().flatten() {
            for unit in std::fs::read_dir(kind.path()).into_iter().flatten().flatten() {
                if old(&unit.path(), 3 * 86_400) {
                    let _ = std::fs::remove_dir_all(unit.path());
                    continue;
                }
                // Trim older rustc `s-*` session folders inside each crate subdir to the newest 1.
                // Never remove a `-working` session or one modified within the last 10 minutes so
                // concurrent `kumi` commands in the same checkout never delete each other's active
                // incremental session out from under `rustc`.
                for crate_dir in std::fs::read_dir(unit.path()).into_iter().flatten().flatten() {
                    if !crate_dir.path().is_dir() {
                        continue;
                    }
                    let mut sessions: Vec<(std::time::SystemTime, PathBuf)> = std::fs::read_dir(crate_dir.path())
                        .into_iter()
                        .flatten()
                        .flatten()
                        .filter(|e| {
                            let name = e.file_name();
                            let s = name.to_string_lossy();
                            s.starts_with("s-") && !s.ends_with("-working") && e.path().is_dir()
                        })
                        .map(|e| {
                            let mtime = e.metadata().and_then(|m| m.modified()).unwrap_or(std::time::UNIX_EPOCH);
                            (mtime, e.path())
                        })
                        .collect();
                    if sessions.len() > 1 {
                        sessions.sort_by_key(|(t, _)| *t);
                        for (_, stale) in &sessions[..sessions.len() - 1] {
                            if old(stale, 600) {
                                let _ = std::fs::remove_dir_all(stale);
                            }
                        }
                    }
                }
            }
        }
    }
    let art = cache_dir().join("art");
    let age = |p: &Path| std::fs::metadata(p).and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok()).map(|d| d.as_secs());
    // Size-bounded LRU eviction runs at most once every 5 minutes so heavy build days never fill disk.
    let size_stamp = cache_dir().join("pruned_size");
    let cap = cache_max_bytes();
    if cap > 0 && !age(&size_stamp).is_some_and(|s| s < 300) {
        let _ = std::fs::create_dir_all(cache_dir());
        let _ = std::fs::write(&size_stamp, "");
        prune_art_by_size(&art, cap, 600);
    }
    let stamp = cache_dir().join("pruned");
    if age(&stamp).is_some_and(|s| s < 86_400) {
        return;
    }
    let _ = std::fs::create_dir_all(cache_dir());
    let _ = std::fs::write(&stamp, "");
    for e in std::fs::read_dir(&art).into_iter().flatten().flatten() {
        if age(&e.path()).is_some_and(|s| s > 7 * 86_400) {
            let _ = std::fs::remove_dir_all(e.path());
        }
    }
    // What was remembered about compilers and linkers: asked again after a month.
    for e in std::fs::read_dir(cache_dir().join("toolchain")).into_iter().flatten().flatten() {
        if age(&e.path()).is_some_and(|s| s > 30 * 86_400) {
            let _ = std::fs::remove_file(e.path());
        }
    }
    // Runtime builds, and dependency builds for toolchains no longer in use.
    for (folder, days) in [("rt", 7), ("deps", 30)] {
        for e in std::fs::read_dir(cache_dir().join(folder)).into_iter().flatten().flatten() {
            if e.path().is_dir() && age(&e.path()).is_some_and(|s| s > days * 86_400) {
                let _ = std::fs::remove_dir_all(e.path());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_parameter_of_run_that_is_not_used_is_no_warning() {
        let warning = |name: &str, line: &str| {
            format!(
                "warning: unused variable: `{name}`\n --> ./scripts/a/b/body.rs:1:10\n  |\n1 | {line}\n  |          ^^ help: if this is intentional, prefix it with an underscore: `_{name}`\n\n"
            )
        };
        let run = "pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {";
        let (input, cx, own) = (warning("input", run), warning("cx", run), warning("spare", "    let spare = 1;"));
        assert_eq!(without_run_params(&format!("{input}warning: 1 warning emitted\n\n")), "");
        assert_eq!(without_run_params(&format!("{input}{cx}warning: 2 warnings emitted\n\n")), "");
        assert_eq!(without_run_params(&format!("{input}{own}warning: 2 warnings emitted\n\n")), format!("{own}warning: 1 warning emitted\n\n"));
        // Beside an error, which is all that is left to read.
        let error = "error[E0425]: cannot find value `x` in this scope\n --> ./scripts/a/b/body.rs:2:5\n\n";
        assert_eq!(
            without_run_params(&format!(
                "{input}{error}error: aborting due to 1 previous error; 1 warning emitted\n\nFor more information about this error, try `rustc --explain E0425`.\n"
            )),
            format!("{error}error: aborting due to 1 previous error\n\nFor more information about this error, try `rustc --explain E0425`.\n")
        );
        // A helper's or a local function's own parameter is the author's.
        let local = warning("input", "fn total(input: &Input) -> i64 {");
        let text = format!("{local}warning: 1 warning emitted\n\n");
        assert_eq!(without_run_params(&text), text);
    }

    #[test]
    fn an_old_compiler_is_named_and_a_new_or_unreadable_one_is_let_through() {
        assert_eq!(super::too_old("rustc 1.85.1 (x)\nrelease: 1.85.1\n").as_deref(), Some("1.85.1"));
        assert_eq!(super::too_old("release: 1.98.0\n"), None);
        assert_eq!(super::too_old("release: 1.99.0-nightly\n"), None);
        assert_eq!(super::too_old("release: 2.0.0\n"), None);
        assert_eq!(super::too_old("something else\n"), None);
    }

    #[test]
    fn packed_relocations_only_where_the_c_library_reads_them() {
        for (said, reads) in [
            ("glibc 2.35\n", false),
            ("glibc 2.36\n", true),
            ("glibc 2.43", true),
            ("glibc 3.0", true),
            ("glibc 1.99", false),
            ("", false),
            ("musl libc (x86_64)", false),
            ("glibc", false),
        ] {
            assert_eq!(super::glibc_reads_packed_relocs(said), reads, "{said:?}");
        }
    }

    use super::*;

    #[test]
    fn a_release_is_stripped_by_the_linker_on_apple_systems_and_by_the_compiler_elsewhere() {
        // On macOS `strip=` makes the compiler run a tool after linking that is not there in
        // every install; nothing of the kind may be asked for.
        let apple = strip_args(true);
        assert!(apple.iter().all(|a| !a.contains("strip")) && apple.contains(&"link-arg=-Wl,-x") && apple.contains(&"link-arg=-Wl,-S"), "{apple:?}");
        assert_eq!(strip_args(false), ["-C", "strip=symbols"]);
        // Every flag is preceded by its `-C`.
        for args in [strip_args(true), strip_args(false)] {
            assert!(args.len() % 2 == 0 && args.chunks(2).all(|c| c[0] == "-C"), "{args:?}");
        }
    }

    #[test]
    fn art_lru_pruning_evicts_oldest_entries_below_cap_and_skips_locked() {
        let base = std::env::temp_dir().join(format!("kumi-art-lru-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        let make = |name: &str, bytes: usize, age_secs: u64| {
            let d = base.join(name);
            std::fs::create_dir_all(&d).unwrap();
            std::fs::write(d.join("blob"), vec![b'x'; bytes]).unwrap();
            let t = std::time::SystemTime::now() - std::time::Duration::from_secs(age_secs);
            let _ = std::fs::File::open(&d).and_then(|f| f.set_modified(t));
        };
        make("oldest", 500, 3600);
        make("locked_old", 500, 3500);
        std::fs::write(base.join("locked_old.lock"), "").unwrap();
        make("mid", 500, 1800);
        make("newest", 500, 60);

        // Cap 1300 -> target 1040; evicts `oldest` (500) and `mid` (500) leaving 1000 <= 1040,
        // skipping `locked_old` and keeping `newest`.
        prune_art_by_size(&base, 1300, 0);
        assert!(!base.join("oldest").exists(), "oldest entry must be evicted");
        assert!(base.join("locked_old").exists(), "locked entry must be preserved");
        assert!(!base.join("mid").exists(), "second-oldest unlocked entry must be evicted to reach 80% target");
        assert!(base.join("newest").exists(), "newest entry must be kept");

        // Fresh entries under min_age_secs are protected from eviction.
        make("too_fresh", 500, 10);
        prune_art_by_size(&base, 800, 600);
        assert!(base.join("too_fresh").exists(), "fresh in-flight entry must not be evicted");

        // `clean_art_in` with an age filter removes only older unlocked entries.
        make("stale_art", 100, 7200);
        let removed = clean_art_in(&base, Some(std::time::Duration::from_secs(3600))).unwrap();
        assert_eq!(removed, 1);
        assert!(!base.join("stale_art").exists());
        assert!(base.join("too_fresh").exists());

        let _ = std::fs::remove_dir_all(&base);
    }

    fn dir(name: &str) -> PathBuf {
        let d = crate::tmpkit::own(std::env::temp_dir().join(format!("kumi-driver-{}-{name}", std::process::id())));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn unit(root: &Path, body: &str) -> Unit {
        let path = root.join("scripts/notes/add/body.rs");
        let code = format!("pub mod add {{\n    const AT: &str = {:?};\n    include!({:?});\n}}\n", root.to_string_lossy(), path.to_string_lossy());
        Unit {
            name: "shard_notes".into(),
            src: root.join(".kumi/gen/shard_notes.rs"),
            sum: code_sum(&code, root),
            code,
            files: vec![(path, body.as_bytes().to_vec())],
            externs: Vec::new(),
            dep_keys: String::new(),
        }
    }

    fn rt() -> Rt {
        Rt {
            rlib: PathBuf::from("/nowhere/libkumi_rt.rlib"),
            cold_rlib: None,
            deps: PathBuf::from("/nowhere/deps"),
            key: "rt-key".into(),
            rustc: PathBuf::from("rustc"),
            linker: None,
            release_linker: None,
            dylib: false,
            sysroot_lib: None,
        }
    }

    #[test]
    fn the_key_holds_everything_that_decides_an_artifact() {
        let root = Path::new("/work/app");
        let base = unit_key_of("cli-1", &unit(root, "fn a() {}"), "test", &rt(), root, false);
        // The same code checked out somewhere else is the same artifact.
        let elsewhere = Path::new("/other/place/app");
        assert_eq!(unit_key_of("cli-1", &unit(elsewhere, "fn a() {}"), "test", &rt(), elsewhere, false), base);
        // Anything else that differs is another artifact: a body, the CLI that generates,
        // compiles and runs it, the kind of artifact, the profile, the runtime, what it links against.
        let mut keys = vec![
            base.clone(),
            unit_key_of("cli-1", &unit(root, "fn a() { }"), "test", &rt(), root, false),
            unit_key_of("cli-2", &unit(root, "fn a() {}"), "test", &rt(), root, false),
            unit_key_of("cli-1", &unit(root, "fn a() {}"), "meta", &rt(), root, false),
            unit_key_of("cli-1", &unit(root, "fn a() {}"), "test", &rt(), root, true),
            unit_key_of("cli-1", &unit(root, "fn a() {}"), "test", &Rt { key: "other-rt".into(), ..rt() }, root, false),
            unit_key_of("cli-1", &Unit { dep_keys: "abc".into(), ..unit(root, "fn a() {}") }, "test", &rt(), root, false),
            unit_key_of("cli-1", &Unit { sum: code_sum("pub mod add {}", root), ..unit(root, "fn a() {}") }, "test", &rt(), root, false),
        ];
        // What it is linked with, where something is linked: a test binary made with another
        // linker, or another version of one, is another artifact; a type check is the same one.
        let with = |id: &str| Rt { linker: Some(Linker { args: vec![], id: id.into() }), ..rt() };
        keys.push(unit_key_of("cli-1", &unit(root, "fn a() {}"), "test", &with("mold 2.40"), root, false));
        keys.push(unit_key_of("cli-1", &unit(root, "fn a() {}"), "test", &with("mold 2.41"), root, false));
        keys.push(unit_key_of("cli-1", &unit(root, "fn a() {}"), "main", &with("mold 2.41"), root, false));
        assert_eq!(unit_key_of("cli-1", &unit(root, "fn a() {}"), "meta", &with("mold 2.40"), root, false), keys[3]);
        assert_eq!(unit_key_of("cli-1", &unit(root, "fn a() {}"), "test", &with("mold 2.40"), root, true), keys[4]);
        // A body moved to another script is not the same input, even with the same bytes.
        let mut moved = unit(root, "fn a() {}");
        moved.files[0].0 = root.join("scripts/notes/other/body.rs");
        keys.push(unit_key_of("cli-1", &moved, "test", &rt(), root, false));
        let distinct: std::collections::BTreeSet<&String> = keys.iter().collect();
        assert_eq!(distinct.len(), keys.len(), "{keys:?}");
        // The fingerprint the real key uses is one: a checksum, worked out when the CLI was built.
        assert!(BUILD.len() == 64 && BUILD.bytes().all(|b| b.is_ascii_hexdigit()));
        assert_eq!(unit_key(&unit(root, "x"), "test", &rt(), root, false), unit_key_of(BUILD, &unit(root, "x"), "test", &rt(), root, false));
    }

    // ------------------------------------------------------------ which compiler

    #[cfg(unix)]
    fn program(path: &Path, text: &str) {
        use std::os::unix::fs::PermissionsExt;
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        // Written beside its place and moved there, as an installer does: the file at `path` is a new one.
        let part = path.with_extension("part");
        std::fs::write(&part, format!("#!/bin/sh\n{text}\n")).unwrap();
        std::fs::set_permissions(&part, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::fs::rename(&part, path).unwrap();
    }

    /// A toolchain as rustup lays one out: `bin/rustc`, the compiler's library beside it. This
    /// `rustc` answers the two questions kumi asks, and counts how often it was asked what it is.
    #[cfg(unix)]
    fn fake_toolchain(home: &Path, name: &str, release: &str) -> PathBuf {
        let dir = home.join("toolchains").join(name);
        std::fs::create_dir_all(dir.join("lib")).unwrap();
        std::fs::write(dir.join("lib/librustc_driver-0123.so"), format!("the compiler {release}")).unwrap();
        std::fs::write(dir.join("lib/libLLVM.so.22"), "llvm").unwrap();
        std::fs::write(dir.join("vv"), format!("rustc {release} (fake)\nbinary: rustc\nrelease: {release}\n")).unwrap();
        program(
            &dir.join("bin/rustc"),
            "here=$(cd \"$(dirname \"$0\")/..\" && pwd -P)\ncase \"$1\" in\n  --print) echo x >> \"$here/located\"; echo \"$here\" ;;\n  -vV) echo x >> \"$here/asked\"; cat \"$here/vv\" ;;\nesac",
        );
        dir
    }

    /// rustup as kumi meets it: a `rustc` on the PATH that is a link to `rustup`, which picks
    /// a toolchain from `RUSTUP_TOOLCHAIN`, a `rust-toolchain` file in the folder it runs in or
    /// above, or the default in its settings, and runs that toolchain's `rustc`.
    #[cfg(unix)]
    fn fake_rustup(d: &Path) -> (Env, PathBuf) {
        let home = d.join("rustup-home");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::write(home.join("settings.toml"), "default_toolchain = \"one\"\n").unwrap();
        program(
            &d.join("bin/rustup"),
            "tc=${RUSTUP_TOOLCHAIN:-}\ndir=$PWD\nwhile [ -z \"$tc\" ] && [ \"$dir\" != / ]; do\n  [ -f \"$dir/rust-toolchain\" ] && tc=$(cat \"$dir/rust-toolchain\")\n  dir=$(dirname \"$dir\")\ndone\n[ -z \"$tc\" ] && tc=$(sed -n 's/^default_toolchain = \"\\(.*\\)\"/\\1/p' \"$RUSTUP_HOME/settings.toml\")\nexec \"$RUSTUP_HOME/toolchains/$tc/bin/rustc\" \"$@\"",
        );
        std::os::unix::fs::symlink("rustup", d.join("bin/rustc")).unwrap();
        for (name, release) in [("one", "1.98.0"), ("two", "1.99.0")] {
            let dir = fake_toolchain(&home, name, release);
            program(&dir.join("bin/cargo"), "exit 1");
        }
        std::os::unix::fs::symlink("rustup", d.join("bin/cargo")).unwrap();
        let mut env = Env::default();
        env.vars.insert("PATH", format!("{}:/usr/bin:/bin", d.join("bin").display()).into());
        env.vars.insert("RUSTUP_HOME", home.clone().into());
        (env, home)
    }

    #[cfg(unix)]
    fn asked(toolchain: &Path) -> usize {
        std::fs::read_to_string(toolchain.join("asked")).map(|t| t.lines().count()).unwrap_or(0)
    }

    /// What `compiler` says the release is, and which `rustc` it would run.
    #[cfg(unix)]
    fn release_in(root: &Path, env: &Env, cache: &Path) -> (String, PathBuf) {
        let (rustc, vv) = compiler(root, env, cache, "cli-1").unwrap();
        (vv.lines().find_map(|l| l.strip_prefix("release: ")).unwrap_or("?").to_string(), rustc)
    }

    #[cfg(unix)]
    #[test]
    fn the_compiler_is_asked_once_and_again_whenever_it_could_be_another() {
        let d = dir("which").canonicalize().unwrap();
        let (env, home) = fake_rustup(&d);
        let (one, two) = (home.join("toolchains/one"), home.join("toolchains/two"));
        let cache = d.join("cache");
        let root = d.join("work/app");
        std::fs::create_dir_all(&root).unwrap();

        // Asked once; after that the answer is known, and it is the toolchain's own rustc that runs.
        for _ in 0..3 {
            assert_eq!(release_in(&root, &env, &cache), ("1.98.0".to_string(), one.join("bin/rustc")));
        }
        assert_eq!(asked(&one), 1);
        // Another checkout is another question (rustup decides by folder).
        let other = d.join("work/other");
        std::fs::create_dir_all(&other).unwrap();
        assert_eq!(release_in(&other, &env, &cache).0, "1.98.0");
        assert_eq!(asked(&one), 2);

        // A toolchain file appears in the app, or above it.
        std::fs::write(root.join("rust-toolchain"), "two").unwrap();
        assert_eq!(release_in(&root, &env, &cache), ("1.99.0".to_string(), two.join("bin/rustc")));
        std::fs::remove_file(root.join("rust-toolchain")).unwrap();
        assert_eq!(release_in(&root, &env, &cache).0, "1.98.0");
        std::fs::write(d.join("work/rust-toolchain"), "two").unwrap();
        assert_eq!(release_in(&root, &env, &cache).0, "1.99.0");
        // It names another toolchain.
        std::fs::write(d.join("work/rust-toolchain"), "one").unwrap();
        assert_eq!(release_in(&root, &env, &cache).0, "1.98.0");
        std::fs::remove_file(d.join("work/rust-toolchain")).unwrap();

        // The environment variable changes.
        let mut pinned = env.clone();
        pinned.vars.insert("RUSTUP_TOOLCHAIN", "two".into());
        assert_eq!(release_in(&root, &pinned, &cache), ("1.99.0".to_string(), two.join("bin/rustc")));
        assert_eq!(release_in(&root, &env, &cache).0, "1.98.0");

        // The name "one" comes to mean another folder (`rustup toolchain link`).
        std::fs::rename(&one, home.join("elsewhere")).unwrap();
        std::os::unix::fs::symlink(&two, &one).unwrap();
        assert_eq!(release_in(&root, &env, &cache), ("1.99.0".to_string(), two.join("bin/rustc")));
        std::fs::remove_file(&one).unwrap();
        std::fs::rename(home.join("elsewhere"), &one).unwrap();
        assert_eq!(release_in(&root, &env, &cache).0, "1.98.0");

        // The default toolchain changes.
        std::fs::write(home.join("settings.toml"), "default_toolchain = \"two\"\n").unwrap();
        assert_eq!(release_in(&root, &env, &cache).0, "1.99.0");
        std::fs::write(home.join("settings.toml"), "default_toolchain = \"one\"\n").unwrap();
        assert_eq!(release_in(&root, &env, &cache).0, "1.98.0");

        // None of that asked a compiler it had already asked about the same state...
        let (before_one, before_two) = (asked(&one), asked(&two));
        for e in [&env, &pinned] {
            release_in(&root, e, &cache);
        }
        assert_eq!((asked(&one), asked(&two)), (before_one, before_two));

        // ...and a record made by another build of the CLI is not believed.
        compiler(&root, &env, &cache, "cli-2").unwrap();
        assert_eq!(asked(&one), before_one + 1);

        // The toolchain is updated where it lies: the same name, the same paths, another compiler.
        std::thread::sleep(std::time::Duration::from_millis(30));
        fake_toolchain(&home, "one", "1.98.7");
        assert_eq!(release_in(&root, &env, &cache).0, "1.98.7");
        // Only the compiler's library is replaced, by one of the same size, with the old one's time put back.
        let lib = one.join("lib/librustc_driver-0123.so");
        let was = std::fs::metadata(&lib).unwrap().modified().unwrap();
        std::fs::write(one.join("vv"), "rustc 1.98.8 (fake)\nrelease: 1.98.8\n").unwrap();
        std::thread::sleep(std::time::Duration::from_millis(30));
        std::fs::write(&lib, "the compiler 1.98.8").unwrap();
        std::fs::File::options().write(true).open(&lib).unwrap().set_modified(was).unwrap();
        assert_eq!(std::fs::metadata(&lib).unwrap().modified().unwrap(), was);
        assert_eq!(release_in(&root, &env, &cache).0, "1.98.8");
        // A library of the compiler's name in a folder the loader looks in first.
        let mut shadowed = env.clone();
        shadowed.vars.insert("LD_LIBRARY_PATH", d.join("shadow").into());
        release_in(&root, &shadowed, &cache);
        let n = asked(&one);
        release_in(&root, &shadowed, &cache);
        assert_eq!(asked(&one), n);
        std::fs::create_dir_all(d.join("shadow")).unwrap();
        std::fs::write(d.join("shadow/librustc_driver-0123.so"), "another").unwrap();
        release_in(&root, &shadowed, &cache);
        assert_eq!(asked(&one), n + 1);

        // A compiler too old for kumi is refused whether it was asked or remembered.
        fake_toolchain(&home, "one", "1.85.0");
        for _ in 0..2 {
            let e = toolchain_in(&root, &env, &cache, "cli-1").err().unwrap_or_default();
            assert!(e.contains("is 1.85.0") && e.contains("fix: rustup update"), "{e}");
        }
        let _ = std::fs::remove_dir_all(d);
    }

    #[cfg(unix)]
    #[test]
    fn a_rustc_that_is_no_proxy_is_remembered_only_when_it_is_the_compiler_itself() {
        let d = dir("which-direct").canonicalize().unwrap();
        let (env, home) = fake_rustup(&d);
        let one = home.join("toolchains/one");
        let cache = d.join("cache");
        let root = d.join("app");
        std::fs::create_dir_all(&root).unwrap();

        // The toolchain's own folder is on the PATH: no proxy, the compiler itself.
        let mut direct = env.clone();
        direct.vars.insert("PATH", format!("{}:/usr/bin:/bin", one.join("bin").display()).into());
        for _ in 0..3 {
            assert_eq!(release_in(&root, &direct, &cache), ("1.98.0".to_string(), one.join("bin/rustc")));
        }
        assert_eq!(asked(&one), 1);
        // It is replaced.
        std::thread::sleep(std::time::Duration::from_millis(30));
        fake_toolchain(&home, "one", "1.98.3");
        assert_eq!(release_in(&root, &direct, &cache).0, "1.98.3");

        // A script called rustc that runs a compiler (a wrapper, another tool's shim): what it
        // runs is its own business, so it is asked every time, and it is what kumi runs.
        let wrap = d.join("wrap/rustc");
        program(&wrap, &format!("exec \"{}\" \"$@\"", one.join("bin/rustc").display()));
        let mut wrapped = env.clone();
        wrapped.vars.insert("PATH", format!("{}:/usr/bin:/bin", d.join("wrap").display()).into());
        let n = asked(&one);
        for i in 1..=3 {
            assert_eq!(release_in(&root, &wrapped, &cache), ("1.98.3".to_string(), wrap.clone()));
            assert_eq!(asked(&one), n + i);
        }
        // The wrapper starts running another compiler: nothing about the wrapper's file changed.
        program(&d.join("else/rustc"), &format!("exec \"{}\" \"$@\"", home.join("toolchains/two/bin/rustc").display()));
        std::fs::remove_file(&wrap).unwrap();
        std::os::unix::fs::symlink(d.join("else/rustc"), &wrap).unwrap();
        assert_eq!(release_in(&root, &wrapped, &cache).0, "1.99.0");

        // A compiler that does not have all of itself beside it (here: an LLVM installed
        // somewhere else) cannot be watched, so it is asked every time.
        std::fs::remove_file(one.join("lib/libLLVM.so.22")).unwrap();
        let located = || std::fs::read_to_string(one.join("located")).map(|t| t.lines().count()).unwrap_or(0);
        let (n, l) = (asked(&one), located());
        for _ in 0..3 {
            assert_eq!(release_in(&root, &direct, &cache), ("1.98.3".to_string(), one.join("bin/rustc")));
        }
        // One question per run, as before anything was remembered: where it lies is known.
        assert_eq!((asked(&one), located()), (n + 3, l + 1));
        // The same through rustup: the toolchain it picks is known, what that says it is, is asked.
        let (n, l) = (asked(&one), located());
        for _ in 0..3 {
            assert_eq!(release_in(&root, &env, &cache), ("1.98.3".to_string(), one.join("bin/rustc")));
        }
        assert_eq!((asked(&one), located()), (n + 3, l + 1));
        // With all of it there again, it is remembered again.
        std::fs::write(one.join("lib/libLLVM.so.22"), "llvm").unwrap();
        let n = asked(&one);
        for _ in 0..3 {
            release_in(&root, &direct, &cache);
        }
        assert_eq!(asked(&one), n + 1);
        std::fs::remove_file(one.join("lib/libLLVM.so.22")).unwrap();

        // No rustc at all, and a PATH that says "whatever folder I am in".
        let mut none = env.clone();
        none.vars.insert("PATH", "/nowhere-at-all".into());
        let e = compiler(&root, &none, &cache, "cli-1").unwrap_err();
        assert!(e.contains("cannot run rustc") && e.contains("fix: install Rust"), "{e}");
        // An entry of the PATH that is not absolute is a folder in the app, as it is for the
        // system when it starts a program there.
        let mut relative = env.clone();
        relative.vars.insert("PATH", format!("tools:{}:/usr/bin:/bin", home.join("toolchains/two/bin").display()).into());
        let two = home.join("toolchains/two");
        assert_eq!(release_in(&root, &relative, &cache), ("1.99.0".to_string(), two.join("bin/rustc")));
        program(&root.join("tools/rustc"), &format!("exec \"{}\" \"$@\"", one.join("bin/rustc").display()));
        assert_eq!(release_in(&root, &relative, &cache), ("1.98.3".to_string(), root.join("tools/rustc")));
        let _ = std::fs::remove_dir_all(d);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_faster_linker_is_found_once_and_named_by_what_it_says_it_is() {
        let d = dir("linker");
        let cache = d.join("cache");
        let mut env = Env::default();
        // Nothing of the machine's own is on this PATH: its mold, if it has one, is not found.
        env.vars.insert("PATH", d.join("bin").into());
        // A toolchain that ships lld for two hosts, as rustup's do, and one that ships none.
        let rustc = d.join("sysroot/bin/rustc");
        let bare = d.join("bare/bin/rustc");
        let (x86, arm) = ("release: 1.98.0\nhost: x86_64-unknown-linux-gnu\n", "release: 1.98.0\nhost: aarch64-unknown-linux-gnu\n");
        for host in ["x86_64-unknown-linux-gnu", "aarch64-unknown-linux-gnu"] {
            let bin = d.join("sysroot/lib/rustlib").join(host).join("bin");
            program(&bin.join("rust-lld"), "echo lld");
            program(&bin.join("gcc-ld/ld.lld"), "echo lld");
        }
        let find = |rustc: &Path, vv: &str, want: Option<&str>| linker(&d, &env, &cache, "cli-1", rustc, vv, want);
        // A cc that takes the linkers named in `takes`, and counts how often it was asked.
        let cc = |takes: &str| {
            program(
                &d.join("bin/cc"),
                &format!(
                    "echo \"$*\" >> '{}'\ncase \"$1\" in\n  -fuse-ld=mold) case '{takes}' in *mold*) echo 'collect2 version 15'; echo 'mold 9.1.0 (compatible with GNU ld)'; exit 0 ;; esac ;;\n  -fuse-ld=lld) case \"$2 {takes}\" in -B*/gcc-ld*lld*) echo 'LLD 22.1.8 (compatible with GNU linkers)'; exit 0 ;; esac ;;\nesac\necho 'unrecognized command line option' >&2\nexit 1",
                    d.join("cc-asked").display()
                ),
            );
        };
        let cc_asked = || std::fs::read_to_string(d.join("cc-asked")).map(|t| t.lines().count()).unwrap_or(0);
        let (lld_id, mold_id) = ("LLD 22.1.8 (compatible with GNU linkers)", "mold 9.1.0 (compatible with GNU ld)");
        let id = |found: Result<Option<Linker>, String>| found.unwrap().map(|l| l.id);
        cc("mold lld");
        program(&d.join("bin/mold"), "echo mold");

        // Where the compiler links with its toolchain's lld by itself, nothing is added, mold
        // or no mold, and cc is not asked.
        assert_eq!(find(&rustc, x86, None), Ok(None));
        assert_eq!(cc_asked(), 0);
        // On another host the toolchain's lld is used, through cc, before mold.
        let lld = find(&rustc, arm, None).unwrap().expect("the toolchain ships lld and cc takes it");
        assert_eq!(lld.id, lld_id);
        assert_eq!(
            lld.args,
            ["-C", "link-arg=-fuse-ld=lld", "-C", &format!("link-arg=-B{}", d.join("sysroot/lib/rustlib/aarch64-unknown-linux-gnu/bin/gcc-ld").display())]
        );
        assert_eq!(find(&rustc, arm, None), Ok(Some(lld)));
        assert_eq!(cc_asked(), 1);
        // A toolchain that ships no lld gets mold, on either host.
        for vv in [x86, arm] {
            let found = find(&bare, vv, None).unwrap().expect("mold is installed and cc takes it");
            assert_eq!((found.id.as_str(), found.args), (mold_id, vec!["-C".to_string(), "link-arg=-fuse-ld=mold".to_string()]));
        }
        assert_eq!(cc_asked(), 2);

        // Asked for by name: that one or an error that says what is missing, never another.
        assert_eq!(id(find(&rustc, x86, Some("mold"))).as_deref(), Some(mold_id));
        assert_eq!(id(find(&rustc, x86, Some("lld"))).as_deref(), Some(lld_id));
        assert_eq!(find(&rustc, arm, Some("default")), Ok(None));
        let e = find(&bare, arm, Some("lld")).unwrap_err();
        assert!(e.contains("ships no lld") && e.contains("fix: unset KUMI_LINKER"), "{e}");
        let e = find(&rustc, arm, Some("gold")).unwrap_err();
        assert!(e.contains("KUMI_LINKER is `gold`") && e.contains("`default`"), "{e}");
        let asked = cc_asked();

        // A C compiler that does not take lld: the next one is tried, and both answers are remembered.
        std::thread::sleep(std::time::Duration::from_millis(30));
        cc("mold");
        for _ in 0..2 {
            assert_eq!(id(find(&rustc, arm, None)).as_deref(), Some(mold_id));
        }
        assert_eq!(cc_asked(), asked + 2);
        // One that takes neither: the compiler's default stays; asked for by name it is an error.
        std::thread::sleep(std::time::Duration::from_millis(30));
        cc("none");
        for _ in 0..2 {
            assert_eq!(find(&rustc, arm, None), Ok(None));
        }
        assert_eq!(cc_asked(), asked + 4);
        assert!(find(&rustc, arm, Some("mold")).unwrap_err().contains("no mold that `cc` can use"));
        // mold is replaced: asked again.
        std::thread::sleep(std::time::Duration::from_millis(30));
        cc("mold");
        assert!(find(&bare, x86, None).unwrap().is_some());
        let asked = cc_asked();
        program(&d.join("bin/mold"), "echo mold 2");
        assert!(find(&bare, x86, None).unwrap().is_some());
        assert_eq!(cc_asked(), asked + 1);
        let _ = std::fs::remove_dir_all(d);
    }

    // ------------------------------------------------------------ one toolchain, and what is marked good

    #[cfg(unix)]
    #[test]
    fn cargo_and_rustc_are_one_toolchain_whatever_each_would_pick_by_itself() {
        let d = dir("one-toolchain").canonicalize().unwrap();
        let (env, home) = fake_rustup(&d);
        let (one, two) = (home.join("toolchains/one"), home.join("toolchains/two"));
        let cache = d.join("cache");
        // The app asks for toolchain "two"; rustup's default is "one", which is what a
        // `cargo` started in the cache folder, or a `rustc` started anywhere else, would get.
        let root = d.join("work/app");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("rust-toolchain"), "two").unwrap();
        let tc = toolchain_in(&root, &env, &cache, "cli-1").unwrap();
        assert!(tc.vv.contains("release: 1.99.0"), "{}", tc.vv);
        assert_eq!((tc.rustc.clone(), tc.cargo()), (two.join("bin/rustc"), two.join("bin/cargo")));
        // Remembered, it is the same pair.
        let again = toolchain_in(&root, &env, &cache, "cli-1").unwrap();
        assert_eq!((again.rustc.clone(), again.cargo(), again.vv), (tc.rustc.clone(), tc.cargo(), tc.vv.clone()));
        // Without the file both are the default's.
        std::fs::remove_file(root.join("rust-toolchain")).unwrap();
        let tc = toolchain_in(&root, &env, &cache, "cli-1").unwrap();
        assert_eq!((tc.rustc.clone(), tc.cargo()), (one.join("bin/rustc"), one.join("bin/cargo")));
        // A `rustc` that wraps a compiler brings that compiler's cargo, not the one on the PATH.
        program(&d.join("wrap/rustc"), &format!("exec \"{}\" \"$@\"", two.join("bin/rustc").display()));
        let mut wrapped = env.clone();
        wrapped.vars.insert("PATH", format!("{}:{}:/usr/bin:/bin", d.join("wrap").display(), d.join("bin").display()).into());
        let tc = toolchain_in(&root, &wrapped, &cache, "cli-1").unwrap();
        assert_eq!((tc.rustc.clone(), tc.cargo()), (d.join("wrap/rustc"), two.join("bin/cargo")));
        let _ = std::fs::remove_dir_all(d);
    }

    /// A `cargo` and two compilers that only say what they would do. This cargo "builds"
    /// rusqlite by writing down which compiler it was told to use (`RUSTC`) or, told nothing,
    /// the one it picks by itself: `own`. A compiler accepts a library only if it made it.
    #[cfg(unix)]
    fn fake_build_tools(d: &Path, own: &str) -> impl Fn(&str) -> Toolchain + use<> {
        for release in ["1.98.0", "1.95.0"] {
            program(
                &d.join(release).join("bin/rustc"),
                &format!(
                    "for a in \"$@\"; do case \"$a\" in rusqlite=*) lib=${{a#rusqlite=}} ;; esac; done\n[ \"$(cat \"$lib\")\" = \"made by {release}\" ] && exit 0\necho 'error[E0514]: found crate `rusqlite` compiled by an incompatible version of rustc' >&2\nexit 1"
                ),
            );
        }
        // Asked for the source of SQLite, it writes down what the vendored crate has in `sys`.
        std::fs::create_dir_all(d.join("sys")).unwrap();
        std::fs::write(
            d.join("sys/Cargo.toml"),
            format!(
                "[package]\nname = \"libsqlite3-sys\"\nversion = \"{SQLITE_SYS}\"\n\n[features]\n{}\nsession = [\n    \"preupdate_hook\",\n]\n",
                SYS_LINE.0
            ),
        )
        .unwrap();
        std::fs::write(d.join("sys/bindings.rs"), SYS_HOOK_FNS.map(|f| format!("unsafe extern \"C\" {{\n    pub fn {f}(db: *mut sqlite3);\n}}\n")).concat())
            .unwrap();
        let cargo = format!(
            "if [ \"$1\" = vendor ]; then\n  mkdir -p vendor/libsqlite3-sys/sqlite3\n  cp '{sys}/Cargo.toml' vendor/libsqlite3-sys/Cargo.toml\n  cp '{sys}/bindings.rs' vendor/libsqlite3-sys/sqlite3/bindgen_bundled_version.rs\n  echo c > vendor/libsqlite3-sys/sqlite3/sqlite3.c\n  echo '{{}}' > vendor/libsqlite3-sys/.cargo-checksum.json\n  exit 0\nfi\necho \"RUSTC=${{RUSTC:-}} wrapper=${{RUSTC_WRAPPER:-}} target=${{CARGO_BUILD_TARGET:-}} flags=${{RUSTFLAGS:-}}\" >> '{log}'\n[ -f '{fail}' ] && {{ echo 'error: could not compile `libsqlite3-sys`' >&2; exit 101; }}\nwith=${{RUSTC:-{own}}}\n[ -f '{stray}' ] && with={own}\nmkdir -p \"$CARGO_TARGET_DIR/release/deps\"\necho \"made by $(basename \"$(dirname \"$(dirname \"$with\")\")\")\" > \"$CARGO_TARGET_DIR/release/deps/librusqlite-0abc.rlib\"",
            sys = d.join("sys").display(),
            log = d.join("cargo-log").display(),
            fail = d.join("cargo-fails").display(),
            stray = d.join("cargo-ignores-rustc").display(),
            own = d.join(own).join("bin/rustc").display(),
        );
        program(&d.join("bin/cargo"), &cargo);
        let d = d.to_path_buf();
        move |release: &str| {
            let mut env = Env::default();
            env.vars.insert("PATH", format!("{}:/usr/bin:/bin", d.join("bin").display()).into());
            Toolchain {
                rustc: d.join(release).join("bin/rustc"),
                vv: format!("release: {release}\n"),
                linker: None,
                release_linker: None,
                root: d.clone(),
                env,
            }
        }
    }

    #[cfg(unix)]
    #[test]
    fn repairing_a_prebuilt_package_after_a_local_fallback_does_not_require_a_cache_clear() {
        let d = dir("deps-repair").canonicalize().unwrap();
        let cache = d.join("cache");
        let tc = fake_build_tools(&d, "1.98.0")("1.98.0");
        let line = "rusqlite = \"1\"";
        let (_, _, key) = deps_recipe(&tc, line);
        let path = format!("deps/{key}/target/release/deps/librusqlite-1234.rlib");
        let packed = cache.join("prebuilt").join(&path);
        std::fs::create_dir_all(packed.parent().unwrap()).unwrap();
        let sum = sha::hex(&sha::sha256(b"shipped"));
        std::fs::write(cache.join("prebuilt/MANIFEST"), format!("kumi-prebuilt 1\nfile {sum} {path}\n")).unwrap();
        std::fs::write(&packed, "damaged").unwrap();

        let (local, _) = runtime_deps(&cache, &tc, line).unwrap();
        assert!(local.join("librusqlite-0abc.rlib").exists());
        std::fs::write(&packed, "shipped").unwrap();
        let (adopted, _) = runtime_deps(&cache, &tc, line).unwrap();
        assert_ne!(local, adopted);
        assert_eq!(std::fs::read(adopted.join("librusqlite-1234.rlib")).unwrap(), b"shipped");
        assert!(local.join("librusqlite-0abc.rlib").exists());
        assert_eq!(std::fs::read_to_string(d.join("cargo-log")).unwrap().lines().count(), 1);
        let _ = std::fs::remove_dir_all(d);
    }

    #[cfg(unix)]
    #[test]
    fn the_dependencies_are_built_by_the_compiler_of_the_run_and_marked_good_only_when_it_can_use_them() {
        let d = dir("deps").canonicalize().unwrap();
        let cache = d.join("cache");
        // By itself this cargo would compile with 1.95.
        let tc = fake_build_tools(&d, "1.95.0");
        let log = || std::fs::read_to_string(d.join("cargo-log")).unwrap_or_default();
        let good = |key: &str| cache.join("deps").join(key).join("ok").exists();
        let line = "rusqlite = \"1\"";

        // It is told to use the run's compiler, and is.
        let (out, key) = runtime_deps(&cache, &tc("1.98.0"), line).unwrap();
        assert_eq!(log().lines().count(), 1);
        assert!(log().contains(&format!("RUSTC={} wrapper= target= flags=", d.join("1.98.0/bin/rustc").display())), "{}", log());
        assert_eq!(std::fs::read_to_string(out.join("librusqlite-0abc.rlib")).unwrap().trim(), "made by 1.98.0");
        assert!(good(&key));
        // SQLite was built from the copy with the one line changed and nothing else: the
        // manifest's other lines, the bindings as shipped. Of the copy the C is not kept.
        let copy = cache.join("deps").join(&key).join(SYS_COPY);
        let manifest = std::fs::read_to_string(copy.join("Cargo.toml")).unwrap();
        assert_eq!(manifest, std::fs::read_to_string(d.join("sys/Cargo.toml")).unwrap().replace(SYS_LINE.0, SYS_LINE.1));
        assert!(manifest.contains(SYS_LINE.1) && !manifest.contains(SYS_LINE.0) && manifest.contains("session = [\n    \"preupdate_hook\",\n]"), "{manifest}");
        assert!(
            copy.join("sqlite3/bindgen_bundled_version.rs").exists() && !copy.join("sqlite3/sqlite3.c").exists() && !copy.join(".cargo-checksum.json").exists()
        );
        assert!(
            std::fs::read_to_string(cache.join("deps").join(&key).join("Cargo.toml"))
                .unwrap()
                .contains(&format!("[patch.crates-io]\nlibsqlite3-sys = {{ path = \"{SYS_COPY}\" }}"))
        );
        // Good once: not built again.
        runtime_deps(&cache, &tc("1.98.0"), line).unwrap();
        assert_eq!(log().lines().count(), 1);
        // Another compiler is another entry, built by that compiler.
        let (out_95, key_95) = runtime_deps(&cache, &tc("1.95.0"), line).unwrap();
        assert!(key_95 != key && std::fs::read_to_string(out_95.join("librusqlite-0abc.rlib")).unwrap().trim() == "made by 1.95.0");

        // A cargo that compiles with another compiler all the same (a setting kumi does not
        // know of): the build "succeeds", the run's compiler cannot use what it made, and
        // nothing says the entry is good. Not on this run, and not on the next.
        let cache = d.join("cache-2");
        let good = |key: &str| cache.join("deps").join(key).join("ok").exists();
        std::fs::write(d.join("cargo-ignores-rustc"), "").unwrap();
        for attempt in 1..=2 {
            let e = runtime_deps(&cache, &tc("1.98.0"), line).unwrap_err();
            assert!(e.contains("cannot use them") && e.contains("E0514"), "{e}");
            assert!(!good(&key) && !cache.join("deps").join(&key).exists(), "attempt {attempt}: a failed build left something behind");
            assert_eq!(log().lines().count(), 2 + attempt, "attempt {attempt}: the failed build was believed");
        }
        // A cargo that fails outright.
        std::fs::remove_file(d.join("cargo-ignores-rustc")).unwrap();
        std::fs::write(d.join("cargo-fails"), "").unwrap();
        let e = runtime_deps(&cache, &tc("1.98.0"), line).unwrap_err();
        assert!(e.contains("building the runtime's dependencies failed") && e.contains("libsqlite3-sys"), "{e}");
        assert!(!cache.join("deps").join(&key).exists());
        // Once the cause is gone, the next run builds it and all is well.
        std::fs::remove_file(d.join("cargo-fails")).unwrap();
        let (_, again) = runtime_deps(&cache, &tc("1.98.0"), line).unwrap();
        assert!(again == key && good(&key));

        // A crate that is not the one the change was written for is not built from: another
        // version, a manifest without the line, shipped bindings without one of the hook's
        // functions, a build that generated its bindings after all. Each says so, and
        // nothing is kept.
        let cache = d.join("cache-3");
        let (sys_manifest, sys_bindings) =
            (std::fs::read_to_string(d.join("sys/Cargo.toml")).unwrap(), std::fs::read_to_string(d.join("sys/bindings.rs")).unwrap());
        let builds = log().lines().count();
        for (file, text, says) in [
            ("Cargo.toml", sys_manifest.replace(SQLITE_SYS, "0.41.0"), "it is another version"),
            (
                "Cargo.toml",
                sys_manifest.replace(SYS_LINE.0, "preupdate_hook = [\"buildtime_bindgen\", \"more\"]"),
                "its manifest has no line `preupdate_hook = [\"buildtime_bindgen\"]`",
            ),
            (
                "bindings.rs",
                sys_bindings.replace("pub fn sqlite3_preupdate_new(", "pub fn sqlite3_preupdate_other("),
                "the bindings it ships do not declare `sqlite3_preupdate_new`",
            ),
        ] {
            std::fs::write(d.join("sys").join(file), text).unwrap();
            let e = runtime_deps(&cache, &tc("1.98.0"), line).unwrap_err();
            assert!(e.contains(says) && e.contains(&format!("written for libsqlite3-sys {SQLITE_SYS}")), "{e}");
            assert!(!cache.join("deps").join(&key).exists() && log().lines().count() == builds, "{says}: built all the same, or something was left behind");
            std::fs::write(d.join("sys/Cargo.toml"), &sys_manifest).unwrap();
            std::fs::write(d.join("sys/bindings.rs"), &sys_bindings).unwrap();
        }
        let _ = std::fs::remove_dir_all(d);
    }

    /// The change to `libsqlite3-sys` is written for one version of it. Whoever moves the
    /// pin (a newer rusqlite) must look at the new version's manifest and shipped bindings
    /// (`SYS_LINE`, `SYS_HOOK_FNS`), then move `SQLITE_SYS`; `sqlite_cold.rs` then proves
    /// the build against the real crate.
    #[test]
    fn the_copy_of_sqlite_is_changed_for_the_version_the_lock_file_pins() {
        let (version, source, checksum) = sys_pin(RT_LOCK).expect("Cargo.lock pins libsqlite3-sys");
        assert_eq!(
            version, SQLITE_SYS,
            "Cargo.lock pins libsqlite3-sys {version}, and `sqlite_source` in driver.rs was written for {SQLITE_SYS}: check `SYS_LINE` and `SYS_HOOK_FNS` against the new version, then move `SQLITE_SYS`"
        );
        assert!(source.starts_with("registry+") && checksum.len() == 64, "{source} {checksum}");
        let (manifest, lock) = sys_project();
        assert!(manifest.contains(&format!("libsqlite3-sys = {{ version = \"={SQLITE_SYS}\", default-features = false }}")), "{manifest}");
        assert!(lock.contains(&format!("checksum = \"{checksum}\"")), "{lock}");
        // The key of the build holds the change: another line is another build.
        let tc = Toolchain {
            rustc: PathBuf::from("rustc"),
            vv: "release: 1.98.0\n".into(),
            linker: None,
            release_linker: None,
            root: PathBuf::new(),
            env: Env::default(),
        };
        let (manifest, flags, key) = deps_recipe(&tc, "rusqlite = \"1\"");
        assert!(manifest.contains(SYS_COPY));
        assert_eq!(
            key,
            key_of(&[
                &tc.vv,
                DEPS_PROFILE,
                &manifest,
                RT_LOCK,
                flags.trim(),
                DEPS_PROBE,
                SQLITE_SYS,
                SYS_LINE.0,
                SYS_LINE.1,
                &sys_project().0,
                "embed-bitcode=no,static-sqlite=4,cgu1-deps",
                SQLITE_CFLAGS.unwrap_or_default()
            ])
        );
        // Another dependency line, another compiler, or FTS5 enabled: another build.
        assert_ne!(key, deps_recipe(&tc, "rusqlite = \"2\"").2);
        assert_eq!(not_ours(" -DSQLITE_MAX_ATTACHED=20  -DSQLITE_DEFAULT_MEMSTATUS=0", &flags), "-DSQLITE_MAX_ATTACHED=20");
        assert_ne!(key, deps_recipe_for(&tc, "rusqlite = \"1\"", true).2);
        let other = Toolchain { vv: "release: 1.99.0\n".into(), ..tc };
        assert_ne!(key, deps_recipe(&other, "rusqlite = \"1\"").2);
    }

    #[test]
    fn the_sqlite_of_the_command_itself_does_not_count_its_memory_under_one_lock() {
        // `.cargo/config.toml` says so, which cargo reads from the folder it is run in.
        if option_env!("LIBSQLITE3_FLAGS").is_none() {
            return println!("skipped: this was not built from the repository's own folder");
        }
        let db = rusqlite::Connection::open_in_memory().unwrap();
        let off: bool = db.query_row("SELECT sqlite_compileoption_used('DEFAULT_MEMSTATUS=0')", [], |r| r.get(0)).unwrap();
        assert!(off, "`kumi test --quick` takes up to three times as long with it");
    }

    #[test]
    fn a_generated_sources_checksum_is_taken_from_its_last_line_only_under_the_very_bytes_it_was_made_from() {
        let root = dir("sum-root");
        let path = root.join(".kumi/gen/shard_notes.rs");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let code = format!("pub mod add {{\n    include!({:?});\n}}\n", root.join("scripts/notes/add/body.rs").to_string_lossy());
        let sum = code_sum(&code, &root);
        // The same source somewhere else has the same checksum; another source has another.
        let elsewhere = Path::new("/other/place");
        assert_eq!(code_sum(&code.replace(&*root.to_string_lossy(), "/other/place"), elsewhere), sum);
        assert_ne!(code_sum(&code.replace("add", "sub"), &root), sum);

        // Written with its checksum in the last line; still a source the compiler accepts as it is.
        assert_eq!(keep_source(&path, &code, &root, "cli-1").unwrap(), sum);
        let line = format!("{}{sum}\n", sum_line_start("cli-1", &root));
        assert!(line.starts_with("// "));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), format!("{code}{line}"));
        // The next run finds it and leaves the file alone.
        let written = std::fs::metadata(&path).unwrap().modified().unwrap();
        std::thread::sleep(std::time::Duration::from_millis(30));
        assert_eq!(keep_source(&path, &code, &root, "cli-1").unwrap(), sum);
        assert_eq!(std::fs::metadata(&path).unwrap().modified().unwrap(), written);

        // A line is believed only under the bytes it was made from, from this build, for this
        // folder, and whole. `planted` is a checksum that is not this source's: wherever the
        // file is anything but that, the checksum is worked out, and the file put right.
        let planted = "0".repeat(64);
        let bad_line = line.replace(&sum, &planted);
        let other = code.replace("add", "sub");
        let cases = [
            ("another source above the line", format!("{other}{bad_line}"), code.clone()),
            ("this source with something added", format!("{code}// more\n{bad_line}"), code.clone()),
            ("another build of the CLI", format!("{code}{}{planted}\n", sum_line_start("cli-2", &root)), code.clone()),
            ("another app folder", format!("{code}{}{planted}\n", sum_line_start("cli-1", elsewhere)), code.clone()),
            ("a line cut short", format!("{code}{}", &bad_line[..bad_line.len() - 9]), code.clone()),
            ("a line without its end", format!("{code}{}", bad_line.trim_end()), code.clone()),
            ("something after the line", format!("{code}{bad_line}\n"), code.clone()),
            ("not a checksum", format!("{code}{}", bad_line.replace(&planted, &"z".repeat(64))), code.clone()),
            ("no line at all", code.clone(), code.clone()),
            ("an empty file", String::new(), code.clone()),
        ];
        for (what, on_disk, code) in cases {
            std::fs::write(&path, on_disk).unwrap();
            assert_eq!(keep_source(&path, &code, &root, "cli-1").unwrap(), sum, "{what}");
            assert_eq!(std::fs::read_to_string(&path).unwrap(), format!("{code}{line}"), "{what}");
        }
        // The source changes: the line of the old one is not taken for it.
        assert_eq!(keep_source(&path, &other, &root, "cli-1").unwrap(), code_sum(&other, &root));
        // Nothing is left beside the file.
        assert_eq!(std::fs::read_dir(path.parent().unwrap()).unwrap().count(), 1);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn the_checksum_of_the_runtimes_sources_is_kept_per_build_and_not_believed_when_it_is_no_checksum() {
        let cache = dir("rt-sum");
        let memo = cache.join("toolchain").join(format!("rt-{BUILD}"));
        let first = runtime_sources_sum(&cache);
        assert!(first.len() == 64 && std::fs::read_to_string(&memo).unwrap() == first);
        // Kept: the next run reads it.
        assert_eq!(runtime_sources_sum(&cache), first);
        // A file that was cut short, or holds something else, is worked out again and replaced.
        for broken in ["", &first[..40], "not a checksum"] {
            std::fs::write(&memo, broken).unwrap();
            assert_eq!(runtime_sources_sum(&cache), first);
            assert_eq!(std::fs::read_to_string(&memo).unwrap(), first);
        }
        // It is a checksum of the sources this CLI carries, each with its name.
        let mut h = sha::Sha256::new();
        for (name, source) in RT_SRC {
            for part in [name, source] {
                h.update(&(part.len() as u64).to_le_bytes());
                h.update(part.as_bytes());
            }
        }
        assert_eq!(sha::hex(&h.finish()), first);
        let _ = std::fs::remove_dir_all(cache);
    }

    #[test]
    fn the_compiler_is_given_a_copy_of_what_was_hashed() {
        let root = dir("snap-root");
        let snap = dir("snap-copy");
        let live = root.join("scripts/notes/add/body.rs");
        std::fs::create_dir_all(live.parent().unwrap()).unwrap();
        // The checkout has moved on since the specs were loaded.
        std::fs::write(&live, "fn newer() {}").unwrap();
        let u = unit(&root, "fn hashed() {}");
        let entry = snapshot(&u, &root, &snap).unwrap();
        assert_eq!(entry, snap.join(".kumi/gen/shard_notes.rs"));
        let code = std::fs::read_to_string(&entry).unwrap();
        // The source includes the copy, which holds the hashed bytes; nothing points at the checkout's file.
        let copy = snap.join("scripts/notes/add/body.rs");
        assert!(code.contains(&format!("include!({:?});", copy.to_string_lossy())), "{code}");
        assert!(!code.contains(&format!("include!({:?})", live.to_string_lossy())), "{code}");
        assert_eq!(std::fs::read_to_string(&copy).unwrap(), "fn hashed() {}");
        // Text that merely mentions the folder is left as it is.
        assert!(code.contains(&format!("const AT: &str = {:?};", root.to_string_lossy())), "{code}");

        // A copy whose path begins like the app folder's, or lies inside it, is still the copy.
        for near in [PathBuf::from(format!("{}-cache/art/k.src1", root.display())), root.join(".cache/art/k.src1")] {
            let entry = snapshot(&u, &root, &near).unwrap();
            assert!(std::fs::read_to_string(&entry).unwrap().contains(&format!("include!({:?});", near.join("scripts/notes/add/body.rs").to_string_lossy())));
            let _ = std::fs::remove_dir_all(format!("{}-cache", root.display()));
        }

        // A source that would have the compiler read something that was not hashed is refused.
        let mut extra = unit(&root, "fn hashed() {}");
        extra.code.push_str(&format!("const STYLE: &[u8] = include_bytes!({:?});\n", root.join("static/app.css").to_string_lossy()));
        let e = snapshot(&extra, &root, &snap).unwrap_err();
        assert!(e.contains("not among its inputs"), "{e}");
        // So is an input the source does not include exactly once.
        let mut unused = unit(&root, "fn hashed() {}");
        unused.files.push((root.join("scripts/notes/gone/body.rs"), b"fn x() {}".to_vec()));
        let e = snapshot(&unused, &root, &snap).unwrap_err();
        assert!(e.contains("0 times, not once"), "{e}");
        for d in [root, snap] {
            let _ = std::fs::remove_dir_all(d);
        }
    }

    #[test]
    fn a_lock_left_by_a_killed_process_is_taken_over() {
        let d = dir("lock");
        let (lock, done) = (d.join("x.lock"), d.join("x/ok"));
        // Left behind long ago by a process that no longer exists.
        std::fs::create_dir(&lock).unwrap();
        let long_ago = std::time::SystemTime::now() - std::time::Duration::from_secs(LOCK_STALE_SECS + 60);
        std::fs::File::open(&lock).unwrap().set_modified(long_ago).unwrap();
        let started = Instant::now();
        let held = Lock::take_or_done(&lock, &done, "x").unwrap().expect("the stale lock is taken over");
        assert!(started.elapsed().as_secs() < 5, "waited {:?} for a dead process", started.elapsed());
        assert!(held.still_held());
        // While it is held it is kept fresh, so nobody takes it for a dead one's.
        std::thread::sleep(std::time::Duration::from_millis(LOCK_BEAT_MS + 600));
        let age = std::fs::metadata(&lock).unwrap().modified().unwrap().elapsed().unwrap();
        assert!(age.as_millis() < (LOCK_BEAT_MS + 400) as u128, "a held lock went {age:?} without a sign of life");
        // Someone waiting for the same work gets `None` once it is done, and the lock goes with its holder.
        std::fs::create_dir_all(done.parent().unwrap()).unwrap();
        std::fs::write(&done, "").unwrap();
        assert!(Lock::take_or_done(&lock, &done, "x").unwrap().is_none());
        drop(held);
        assert!(!lock.exists());
        // A holder that stood still until its lock looked dead finds out, and leaves the new holder's lock alone.
        let slow = Lock::take_or_done(&lock, &d.join("never"), "x").unwrap().unwrap();
        slow.alive.store(false, Ordering::Relaxed);
        std::thread::sleep(std::time::Duration::from_millis(200));
        std::fs::File::open(&lock).unwrap().set_modified(long_ago).unwrap();
        let taker = Lock::take_or_done(&lock, &d.join("never"), "x").unwrap().unwrap();
        assert!(!slow.still_held() && taker.still_held());
        drop(slow);
        assert!(lock.exists() && taker.still_held(), "the lock of the one who took over was removed by the one it was taken from");
        drop(taker);
        assert!(!lock.exists());
        // A lock left behind by a SIGKILL'd process (fresh mtime, `owner` + `held` present,
        // kernel flock released on process exit) is reclaimed immediately without waiting 20 s.
        std::fs::create_dir(&lock).unwrap();
        std::fs::write(lock.join("held"), "").unwrap();
        std::fs::write(lock.join("owner"), "999999 deadbeef00000001").unwrap();
        let t0 = Instant::now();
        let reclaimed = Lock::take_or_done(&lock, &d.join("never"), "x").unwrap().expect("dead-holder lock reclaimed immediately");
        assert!(t0.elapsed() < std::time::Duration::from_secs(2), "took {:?} to reclaim dead-holder lock", t0.elapsed());
        assert!(reclaimed.still_held());
        drop(reclaimed);
        assert!(!lock.exists());
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn cache_dir_prefers_kumi_cache_then_xdg_then_home_then_tmp() {
        assert_eq!(cache_dir_from(Some("/srv/kumi-cache".into()), Some("/var/cache".into()), Some("/root".into())), PathBuf::from("/srv/kumi-cache"));
        assert_eq!(cache_dir_from(None, Some("/var/cache".into()), Some("/root".into())), PathBuf::from("/var/cache/kumi"));
        assert_eq!(cache_dir_from(Some("  ".into()), Some("".into()), Some("/root".into())), PathBuf::from("/root/.cache/kumi"));
        assert_eq!(cache_dir_from(None, None, None), PathBuf::from("/tmp/.cache/kumi"));
    }

    #[cfg(unix)]
    #[test]
    fn cargo_1100_build_unit_layout_stages_rlibs_and_sqlite_archive() {
        let d = dir("cargo1100").canonicalize().unwrap();
        let cache = d.join("cache");
        let tc = fake_build_tools(&d, "1.100.1");
        // Replace fake rustc for 1.100.1 and fake cargo to simulate Cargo 1.100's per-unit
        // layout (no `target/release/deps/` directory created by cargo at all; artifacts live
        // under `target/release/build/<pkg>/<unit>/out/` and are reported via JSON stdout).
        program(
            &d.join("1.100.1/bin/rustc"),
            "for a in \"$@\"; do case \"$a\" in rusqlite=*) lib=${a#rusqlite=} ;; esac; done\n[ \"$(cat \"$lib\")\" = \"made by 1.100.1\" ] && exit 0\necho 'probe mismatch' >&2\nexit 1",
        );
        let cargo = format!(
            concat!(
                "if [ \"$1\" = vendor ]; then\n",
                "  mkdir -p vendor/libsqlite3-sys/sqlite3\n",
                "  cp '{sys}/Cargo.toml' vendor/libsqlite3-sys/Cargo.toml\n",
                "  cp '{sys}/bindings.rs' vendor/libsqlite3-sys/sqlite3/bindgen_bundled_version.rs\n",
                "  echo c > vendor/libsqlite3-sys/sqlite3/sqlite3.c\n",
                "  echo '{{}}' > vendor/libsqlite3-sys/.cargo-checksum.json\n",
                "  exit 0\n",
                "fi\n",
                "unit_sq=\"$CARGO_TARGET_DIR/release/build/libsqlite3-sys/u01/out\"\n",
                "unit_ru=\"$CARGO_TARGET_DIR/release/build/rusqlite/u02/out\"\n",
                "mkdir -p \"$unit_sq\" \"$unit_ru\"\n",
                "printf 'sqlite-archive-bytes' > \"$unit_sq/libsqlite3.a\"\n",
                "printf 'made by 1.100.1' > \"$unit_ru/librusqlite-0abc.rlib\"\n",
                "printf '{{\"reason\":\"build-script-executed\",\"package_id\":\"libsqlite3-sys\",\"out_dir\":\"%s\"}}\\n' \"$unit_sq\"\n",
                "printf '{{\"reason\":\"compiler-artifact\",\"package_id\":\"rusqlite\",\"filenames\":[\"%s/librusqlite-0abc.rlib\"]}}\\n' \"$unit_ru\"\n",
                "printf '{{\"reason\":\"build-finished\",\"success\":true}}\\n'\n",
            ),
            sys = d.join("sys").display(),
        );
        program(&d.join("bin/cargo"), &cargo);

        let t1100 = tc("1.100.1");
        let (out, key) = runtime_deps(&cache, &t1100, "rusqlite = \"1\"").unwrap();
        assert_eq!(std::fs::read_to_string(out.join("librusqlite-0abc.rlib")).unwrap(), "made by 1.100.1");
        assert!(cache.join("deps").join(&key).join("ok").exists());
        // Intermediate `build/` directory was cleaned up while staged `deps/` artifact stayed intact.
        assert!(!cache.join("deps").join(&key).join("target/release/build").exists());
        // `libsqlite3.a` from `build-script-executed`'s `out_dir` was cached for reuse.
        let sqlite_cached = std::fs::read_dir(cache.join("sqlite"))
            .unwrap()
            .flatten()
            .any(|e| std::fs::read_to_string(e.path().join("libsqlite3.a")).ok().as_deref() == Some("sqlite-archive-bytes"));
        assert!(sqlite_cached, "expected libsqlite3.a to be saved into <cache>/sqlite/");
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn test_consts_key_tracks_schema_and_pre_filter_skips_unpicked_shards() {
        let root = dir("prefilter");
        std::fs::write(root.join("kumi.toml"), "name = \"pf\"\n").unwrap();
        std::fs::write(root.join("schema.sql"), "CREATE TABLE items (id INTEGER PRIMARY KEY, name TEXT NOT NULL);\n").unwrap();
        for (shard, name, view) in
            [("alpha", "one", "<p>{{ n }}</p>\n"), ("alpha", "two", "<p>{{ missing_in_two }}</p>\n"), ("beta", "three", "<p>{{ missing_in_beta }}</p>\n")]
        {
            let sc = root.join(format!("scripts/{shard}/{name}"));
            std::fs::create_dir_all(&sc).unwrap();
            std::fs::write(
                sc.join("spec.toml"),
                format!(
                    "kind = \"page\"\nroute = \"GET /{shard}/{name}\"\nactor = \"public\"\n[input]\n[output]\nn = \"int\"\n[effects]\nread = [\"items\"]\n[query.q]\nsql = \"SELECT COUNT(*) FROM items\"\nreturns = \"scalar:int\"\nallow_scan = true\n[[example]]\nname = \"counts\"\ninput = {{}}\nok = {{ n = 0 }}\n"
                ),
            )
            .unwrap();
            std::fs::write(sc.join("body.rs"), "pub fn run(cx: &mut Cx, _input: Input) -> Result<Output, Error> { Ok(Output { n: cx.db.q()? }) }\n").unwrap();
            std::fs::write(sc.join("view.html"), view).unwrap();
        }
        let mut d = crate::diag::Diags::default();
        let mut app = crate::spec::load(&root, &mut d).unwrap();
        assert!(d.ok(), "{:?}", d.list);
        crate::sql::check(&mut app, &std::collections::BTreeSet::new(), &mut d);
        assert!(d.ok(), "{:?}", d.list);

        // TestConsts checksum changes when schema changes so cached per-script test keys invalidate.
        let tc1 = TestConsts::new(&app, false);
        let mut app2 = app.clone();
        app2.schema.push_str("CREATE TABLE extra (id INTEGER PRIMARY KEY);\n");
        app2.test_sql_literals = std::sync::OnceLock::new();
        let tc2 = TestConsts::new(&app2, false);
        assert_ne!(tc1.sum(false), tc2.sum(false));

        // Targeting only `alpha/one` via `opts.only` skips codegen for `alpha/two` and `beta/three`
        // (both have invalid template fields that would trigger E020 if generated).
        let opts = Opts {
            release: false,
            fresh: false,
            filter: None,
            skip: std::collections::BTreeSet::new(),
            only: Some(std::collections::BTreeSet::from(["alpha/one".to_string()])),
        };
        let mut gen_diags = crate::diag::Diags::default();
        let rep = run(&app, Mode::Test, &opts, &mut gen_diags).unwrap();
        assert!(gen_diags.ok(), "excluded scripts should not have been generated: {:?}", gen_diags.list);
        assert!(rep.tests_passed >= 2, "expected alpha/one tests to pass: {}", rep.tests_passed);
        // Second run with the same target hits the per-script cache cleanly.
        let rep2 = run(&app, Mode::Test, &opts, &mut gen_diags).unwrap();
        assert_eq!(rep2.tests_run, 0);
        assert_eq!(rep2.tests_cached, 1);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn mold_icf_safe_requires_mold_1_1_or_newer() {
        assert!(!mold_supports_icf_safe("mold 1.0.3 (compatible with GNU ld)"));
        assert!(!mold_supports_icf_safe("mold 0.9.1"));
        assert!(mold_supports_icf_safe("mold 1.1.0 (compatible with GNU ld)"));
        assert!(mold_supports_icf_safe("mold 2.31.0 (compatible with GNU ld)"));
        assert!(!mold_supports_icf_safe("LLD 19.1.7"));
    }
}
