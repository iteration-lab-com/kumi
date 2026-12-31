//! What a test binary puts in the temp folder is gone when the binary ends, whether its tests
//! passed or failed. A test names a path with `own`; it is removed, with everything in it,
//! when the process exits (the test harness exits the ordinary way after a failed test too).
//!
//! Why at the end of the binary and not of each test: the tests of one binary share what the
//! first of them built (an app's binary, a server), and a `static` is never dropped.
//!
//! `KUMI_KEEP_TMP=1` keeps everything and prints each path that is still there, to look at
//! what a failed test left.
#![allow(dead_code)]
use std::path::{Path, PathBuf};
use std::sync::{Mutex, Once};

type Job = Box<dyn FnOnce() + Send>;

static AT_END: Mutex<Vec<Job>> = Mutex::new(Vec::new());
static HOOK: Once = Once::new();

// The C library's own hook for the end of a process: std has none, and this needs no crate.
unsafe extern "C" {
    fn atexit(callback: extern "C" fn()) -> i32;
}

extern "C" fn end() {
    // Newest first, so that what was started last is stopped first.
    loop {
        let job = AT_END.lock().unwrap_or_else(|e| e.into_inner()).pop();
        let Some(job) = job else { break };
        // Nothing may unwind out of here.
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(job));
    }
}

/// Run `job` when this test binary ends.
pub fn at_end(job: impl FnOnce() + Send + 'static) {
    HOOK.call_once(|| {
        // SAFETY: `end` is a plain function that lives as long as the program, which is all
        // `atexit` asks of its argument.
        unsafe {
            atexit(end);
        }
    });
    AT_END.lock().unwrap_or_else(|e| e.into_inner()).push(Box::new(job));
}

/// Whether `KUMI_KEEP_TMP` asks to keep what the tests made.
pub fn keep() -> bool {
    std::env::var_os("KUMI_KEEP_TMP").is_some_and(|v| !v.is_empty() && v != "0")
}

/// Remove a folder with everything in it, or a file with the files SQLite keeps beside a
/// database of that name and the one a server's worker locks there (`<database>-lock`).
pub fn remove(path: &Path) {
    if path.is_dir() {
        let _ = std::fs::remove_dir_all(path);
        return;
    }
    let _ = std::fs::remove_file(path);
    for beside in ["-wal", "-shm", "-journal", "-lock"] {
        let mut name = path.as_os_str().to_os_string();
        name.push(beside);
        let _ = std::fs::remove_file(PathBuf::from(name));
    }
}

/// `path` belongs to this test binary: whatever is there when the binary ends is removed
/// (kept, and printed, under `KUMI_KEEP_TMP`). Returns the path, so it wraps the expression
/// that names it.
pub fn own(path: PathBuf) -> PathBuf {
    let mine = path.clone();
    at_end(move || {
        if !keep() {
            remove(&mine);
        } else if mine.exists() {
            eprintln!("KUMI_KEEP_TMP: kept {}", mine.display());
        }
    });
    path
}

/// A program from outside this suite (a compiler, a JavaScript runtime, a build tool), to be
/// started with a temp folder of its own, which this test binary owns. Such programs leave
/// things in the temp folder they are given and never come back for them: `swiftc` a
/// `TemporaryDirectory.*` folder per run, Bun a `BlobRegistryFiles-*` one. In the machine's
/// own temp folder nothing would ever remove those.
pub fn tool(program: impl AsRef<std::ffi::OsStr>) -> std::process::Command {
    static DIR: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    let dir = DIR.get_or_init(|| {
        let dir = own(std::env::temp_dir().join(format!("kumi-tools-{}", std::process::id())));
        let _ = std::fs::create_dir_all(&dir);
        dir
    });
    let mut command = std::process::Command::new(program);
    command.env("TMPDIR", dir);
    command
}
