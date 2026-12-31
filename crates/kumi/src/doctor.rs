//! `kumi doctor`: inspect this machine's toolchain, prebuilt runtime cache, and optional
//! target dependencies (fast linker, islands bundler, PostgreSQL, desktop, mobile).
//!
//! Works inside or outside a Kumi app folder, writes nothing, and exits 0 when all required
//! checks pass (or 1 when a required tool is missing or too old).
use std::path::{Path, PathBuf};
use std::process::Command;

const MIN_RUSTC_MAJOR: u32 = 1;
const MIN_RUSTC_MINOR: u32 = 98;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Status {
    Ok,
    Warn,
    Missing,
    Info,
}

impl Status {
    fn as_str(self) -> &'static str {
        match self {
            Status::Ok => "ok",
            Status::Warn => "warn",
            Status::Missing => "missing",
            Status::Info => "info",
        }
    }
}

struct Check {
    name: &'static str,
    category: &'static str,
    status: Status,
    detail: String,
    fix: Option<String>,
}

struct AppSummary {
    name: String,
    root: PathBuf,
    database: String,
    has_desktop: bool,
    has_mobile: bool,
    has_islands: bool,
    pin: Option<(String, String)>,
}

pub fn run(dir: Option<&Path>, json: bool) -> i32 {
    let app = detect_app(dir);
    let mut checks = Vec::new();

    // 1. rustc (required, >= 1.98)
    let rustc_vv = run_stdout("rustc", &["-vV"]);
    let rustc_v = run_stdout("rustc", &["--version"]);
    match (&rustc_v, &rustc_vv) {
        (Some(ver), Some(vv)) => {
            let line = ver.lines().next().unwrap_or(ver).trim().to_string();
            let host = vv.lines().find_map(|l| l.strip_prefix("host: ")).unwrap_or("").trim();
            if let Some((maj, min)) = parse_rustc_version(&line) {
                if (maj, min) >= (MIN_RUSTC_MAJOR, MIN_RUSTC_MINOR) {
                    let detail = if host.is_empty() { line } else { format!("{line} ({host})") };
                    checks.push(Check { name: "rustc", category: "core", status: Status::Ok, detail, fix: None });
                } else {
                    checks.push(Check {
                        name: "rustc",
                        category: "core",
                        status: Status::Missing,
                        detail: format!("{line} (needs >= {MIN_RUSTC_MAJOR}.{MIN_RUSTC_MINOR})"),
                        fix: Some("rustup update stable".into()),
                    });
                }
            } else {
                checks.push(Check { name: "rustc", category: "core", status: Status::Ok, detail: line, fix: None });
            }
        }
        _ => checks.push(Check {
            name: "rustc",
            category: "core",
            status: Status::Missing,
            detail: "not found on PATH".into(),
            fix: Some("install Rust >= 1.98: https://rustup.rs".into()),
        }),
    }

    // 2. cargo (required)
    match run_stdout("cargo", &["--version"]) {
        Some(ver) => {
            checks.push(Check { name: "cargo", category: "core", status: Status::Ok, detail: ver.lines().next().unwrap_or("").trim().to_string(), fix: None })
        }
        None => checks.push(Check {
            name: "cargo",
            category: "core",
            status: Status::Missing,
            detail: "not found on PATH".into(),
            fix: Some("install Rust & Cargo via https://rustup.rs".into()),
        }),
    }

    // 3. C compiler / linker (required for linking binaries and building SQLite if no prebuilt)
    let cc_found = ["cc", "clang", "gcc"].iter().find_map(|bin| {
        let out = run_stdout(bin, &["--version"])?;
        let first = out.lines().next().unwrap_or(bin).trim();
        Some(format!("{bin} ({first})"))
    });
    match cc_found {
        Some(detail) => checks.push(Check { name: "cc", category: "core", status: Status::Ok, detail, fix: None }),
        None => checks.push(Check {
            name: "cc",
            category: "core",
            status: Status::Missing,
            detail: "no C compiler (`cc`, `clang`, or `gcc`) found on PATH".into(),
            fix: Some(if cfg!(target_os = "macos") {
                "xcode-select --install".into()
            } else {
                "install a C toolchain (e.g. `sudo apt install build-essential` or `clang`)".into()
            }),
        }),
    }

    // 4. Kumi cache & prebuilt runtime status
    let cache = crate::driver::cache_dir();
    let rustc_line = rustc_v.as_deref().and_then(|s| s.lines().next()).unwrap_or("").trim();
    let prebuilt = inspect_prebuilt(&cache, rustc_line);
    checks.push(prebuilt);

    // 5. Fast linker (optional on Linux, built-in ld64 on macOS)
    if cfg!(target_os = "macos") {
        checks.push(Check { name: "linker", category: "speed", status: Status::Ok, detail: "Apple ld64 (built-in)".into(), fix: None });
    } else if let Some(ver) = run_stdout("mold", &["--version"]) {
        checks.push(Check { name: "linker", category: "speed", status: Status::Ok, detail: ver.lines().next().unwrap_or("mold").trim().into(), fix: None });
    } else if let Some(ver) = run_stdout("lld", &["--version"]).or_else(|| run_stdout("ld.lld", &["--version"])) {
        checks.push(Check { name: "linker", category: "speed", status: Status::Ok, detail: ver.lines().next().unwrap_or("lld").trim().into(), fix: None });
    } else {
        checks.push(Check {
            name: "linker",
            category: "speed",
            status: Status::Info,
            detail: "using system default linker (no `mold` or `lld` found)".into(),
            fix: Some("install `mold` (fastest) or `lld` for ~3x faster dev/release links".into()),
        });
    }

    // 6. Islands bundler (`bun` or `esbuild`)
    let want_islands = app.as_ref().is_some_and(|a| a.has_islands);
    if let Some(ver) = run_stdout("bun", &["--version"]) {
        checks.push(Check { name: "islands", category: "optional", status: Status::Ok, detail: format!("bun {}", ver.trim()), fix: None });
    } else if let Some(ver) = run_stdout("esbuild", &["--version"]) {
        checks.push(Check { name: "islands", category: "optional", status: Status::Ok, detail: format!("esbuild {}", ver.trim()), fix: None });
    } else {
        checks.push(Check {
            name: "islands",
            category: "optional",
            status: if want_islands { Status::Warn } else { Status::Info },
            detail: "neither `bun` nor `esbuild` found (only needed for TypeScript files in islands/)".into(),
            fix: Some("install Bun (https://bun.sh) or esbuild to bundle TypeScript islands".into()),
        });
    }

    // 7. PostgreSQL (required only for database = "postgres" apps)
    let want_pg = app.as_ref().is_some_and(|a| a.database == "postgres");
    let pg_ver = run_stdout("postgres", &["--version"]).or_else(find_pg_bin_version);
    match pg_ver {
        Some(ver) => checks.push(Check {
            name: "postgres",
            category: "optional",
            status: Status::Ok,
            detail: ver.lines().next().unwrap_or("postgres").trim().into(),
            fix: None,
        }),
        None => checks.push(Check {
            name: "postgres",
            category: "optional",
            status: if want_pg { Status::Warn } else { Status::Info },
            detail: "local `postgres` server not found (only needed for `database = \"postgres\"` apps without KUMI_PG)".into(),
            fix: Some(if cfg!(target_os = "macos") {
                "brew install postgresql@17".into()
            } else {
                "install PostgreSQL (e.g. `sudo apt install postgresql`) or set KUMI_PG=<url>".into()
            }),
        }),
    }

    // 8. Desktop target prerequisites
    let want_desktop = app.as_ref().is_some_and(|a| a.has_desktop);
    checks.push(check_desktop(want_desktop));

    // 9. Mobile target prerequisites (iOS on macOS, Android on any OS)
    let want_mobile = app.as_ref().is_some_and(|a| a.has_mobile);
    if cfg!(target_os = "macos") {
        let xcode = run_stdout("xcodebuild", &["-version"]);
        checks.push(match xcode {
            Some(ver) => Check {
                name: "mobile-ios",
                category: "optional",
                status: Status::Ok,
                detail: ver.lines().next().unwrap_or("xcodebuild").trim().into(),
                fix: None,
            },
            None => Check {
                name: "mobile-ios",
                category: "optional",
                status: if want_mobile { Status::Warn } else { Status::Info },
                detail: "`xcodebuild` not found (needed for `kumi mobile ios` builds)".into(),
                fix: Some("install Xcode from the App Store and run `sudo xcode-select -s /Applications/Xcode.app`".into()),
            },
        });
    }
    let has_java = run_stdout("java", &["-version"]).is_some() || run_stderr_ok("java", &["-version"]);
    let has_adb = run_stdout("adb", &["version"]).is_some() || find_android_adb().is_some();
    checks.push(if has_java && has_adb {
        Check { name: "mobile-android", category: "optional", status: Status::Ok, detail: "java + adb available".into(), fix: None }
    } else {
        Check {
            name: "mobile-android",
            category: "optional",
            status: if want_mobile { Status::Warn } else { Status::Info },
            detail: format!(
                "Android toolchain incomplete (java: {}, adb: {}; only needed for `kumi mobile android`)",
                if has_java { "ok" } else { "missing" },
                if has_adb { "ok" } else { "missing" }
            ),
            fix: Some("install JDK 17+ and Android SDK platform-tools (`adb`)".into()),
        }
    });

    // 10. Optional app version pin check
    if let Some(ref info) = app
        && let Some((ref pin_file, ref pin)) = info.pin
    {
        let current = crate::self_update::SemVer::current();
        let matched = crate::self_update::VersionReq::parse(pin).is_ok_and(|req| req.matches(current));
        if matched {
            checks.push(Check {
                name: "app-pin",
                category: "app",
                status: Status::Ok,
                detail: format!("{pin_file} pins {pin} (satisfied by installed {current})"),
                fix: None,
            });
        } else {
            checks.push(Check {
                name: "app-pin",
                category: "app",
                status: Status::Warn,
                detail: format!("{pin_file} pins {pin}, installed kumi is {current}"),
                fix: Some(format!("run `kumi self-update` or update the version pin in {pin_file}")),
            });
        }
    }

    let core_failed = checks.iter().filter(|c| c.category == "core" && c.status == Status::Missing).count();
    let warnings = checks.iter().filter(|c| c.status == Status::Warn).count();
    let ok = core_failed == 0;

    if json {
        print_json(ok, app.as_ref(), &checks);
    } else {
        print_human(ok, core_failed, warnings, app.as_ref(), &checks);
    }
    if ok { 0 } else { 1 }
}

fn check_desktop(want: bool) -> Check {
    if cfg!(target_os = "macos") {
        match run_stdout("swiftc", &["--version"]) {
            Some(ver) => {
                Check { name: "desktop", category: "optional", status: Status::Ok, detail: ver.lines().next().unwrap_or("swiftc").trim().into(), fix: None }
            }
            None => Check {
                name: "desktop",
                category: "optional",
                status: if want { Status::Warn } else { Status::Info },
                detail: "`swiftc` not found (needed for `kumi desktop macos`)".into(),
                fix: Some("xcode-select --install".into()),
            },
        }
    } else if cfg!(target_os = "linux") {
        let wk = run_stdout("pkg-config", &["--modversion", "webkit2gtk-4.1"]).or_else(|| run_stdout("pkg-config", &["--modversion", "webkit2gtk-4.0"]));
        match wk {
            Some(ver) => Check { name: "desktop", category: "optional", status: Status::Ok, detail: format!("webkit2gtk {}", ver.trim()), fix: None },
            None => Check {
                name: "desktop",
                category: "optional",
                status: if want { Status::Warn } else { Status::Info },
                detail: "`webkit2gtk-4.1` dev headers not found (only needed for `kumi desktop linux`)".into(),
                fix: Some("sudo apt install libwebkit2gtk-4.1-dev pkg-config".into()),
            },
        }
    } else {
        Check {
            name: "desktop",
            category: "optional",
            status: Status::Info,
            detail: "WebView2 runtime (built into Windows 11; needed for `kumi desktop windows`)".into(),
            fix: None,
        }
    }
}

fn inspect_prebuilt(cache: &Path, rustc_line: &str) -> Check {
    let mut roots = vec![cache.join("prebuilt")];
    if let Ok(exe) = std::env::current_exe()
        && let Some(parent) = exe.parent()
    {
        roots.push(parent.join("prebuilt"));
        if let Some(grand) = parent.parent() {
            roots.push(grand.join("lib").join("kumi").join("prebuilt"));
        }
    }
    for root in &roots {
        let manifest_path = root.join("MANIFEST");
        if let Ok(manifest) = std::fs::read_to_string(&manifest_path) {
            let theirs = manifest.lines().find_map(|l| l.strip_prefix("rustc ")).unwrap_or("").trim();
            if !rustc_line.is_empty() && theirs == rustc_line {
                return Check {
                    name: "prebuilt",
                    category: "speed",
                    status: Status::Ok,
                    detail: format!("matched prebuilt runtime at {} (sub-second cold builds)", root.display()),
                    fix: None,
                };
            }
            return Check {
                name: "prebuilt",
                category: "speed",
                status: Status::Info,
                detail: format!(
                    "prebuilt at {} is for `{theirs}` (current `{rustc_line}`); Kumi will compile runtime once into {}",
                    root.display(),
                    cache.display()
                ),
                fix: Some("run `sh tools/release.sh --prebuilt` or match the release rustc for instant cold builds".into()),
            };
        }
    }
    Check {
        name: "prebuilt",
        category: "speed",
        status: Status::Info,
        detail: format!("no prebuilt runtime found; first build compiles SQLite + runtime once into {}", cache.display()),
        fix: None,
    }
}

fn detect_app(dir: Option<&Path>) -> Option<AppSummary> {
    let root = crate::find_root(dir.map(Path::to_path_buf)).ok()?;
    let text = std::fs::read_to_string(root.join("kumi.toml")).ok()?;
    let table: toml::Table = text.parse().ok()?;
    let name = table.get("name").and_then(|v| v.as_str()).unwrap_or("app").to_string();
    let database = table.get("database").and_then(|v| v.as_str()).unwrap_or("sqlite").to_string();
    let has_desktop = table.contains_key("desktop");
    let has_mobile = table.contains_key("mobile");
    let pin = crate::self_update::pinned_in_table(&root, &table).ok().flatten();
    let has_islands = root.join("islands").is_dir()
        && std::fs::read_dir(root.join("islands")).ok().is_some_and(|mut it| it.any(|e| e.ok().is_some_and(|e| e.path().is_file())));
    Some(AppSummary { name, root, database, has_desktop, has_mobile, has_islands, pin })
}

fn parse_rustc_version(line: &str) -> Option<(u32, u32)> {
    let ver = line.split_whitespace().nth(1)?;
    let mut parts = ver.split('.');
    let major: u32 = parts.next()?.parse().ok()?;
    let minor: u32 = parts.next()?.parse().ok()?;
    Some((major, minor))
}

fn run_stdout(program: &str, args: &[&str]) -> Option<String> {
    let out = Command::new(program).args(args).output().ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

fn run_stderr_ok(program: &str, args: &[&str]) -> bool {
    Command::new(program).args(args).output().ok().is_some_and(|o| o.status.success())
}

fn find_android_adb() -> Option<PathBuf> {
    let home = std::env::var_os("HOME").map(PathBuf::from)?;
    for rel in ["Android/Sdk/platform-tools/adb", "Library/Android/sdk/platform-tools/adb"] {
        let p = home.join(rel);
        if p.is_file() {
            return Some(p);
        }
    }
    None
}

fn find_pg_bin_version() -> Option<String> {
    let candidates = ["/usr/lib/postgresql", "/opt/homebrew/opt", "/usr/local/opt"];
    for base in candidates {
        let Ok(entries) = std::fs::read_dir(base) else { continue };
        for entry in entries.flatten() {
            let p = entry.path().join("bin/postgres");
            if p.is_file()
                && let Some(out) = run_stdout(p.to_str()?, &["--version"])
            {
                return Some(out);
            }
        }
    }
    None
}

fn print_human(ok: bool, core_failed: usize, warnings: usize, app: Option<&AppSummary>, checks: &[Check]) {
    println!("kumi doctor · {} ({}-{})", env!("CARGO_PKG_VERSION"), std::env::consts::OS, std::env::consts::ARCH);
    if let Some(a) = app {
        let mut targets = vec!["web"];
        if a.has_desktop {
            targets.push("desktop");
        }
        if a.has_mobile {
            targets.push("mobile");
        }
        println!("  app       {} ({}, targets: {}, at {})", a.name, a.database, targets.join("+"), a.root.display());
    }
    for c in checks {
        let tag = match c.status {
            Status::Ok => "ok     ",
            Status::Warn => "warn   ",
            Status::Missing => "MISSING",
            Status::Info => "info   ",
        };
        println!("  [{tag}] {:<15} {}", c.name, c.detail);
        if let Some(ref fix) = c.fix
            && c.status != Status::Ok
        {
            println!("            fix: {fix}");
        }
    }
    if ok {
        if warnings == 0 {
            println!("kumi doctor: ready");
        } else {
            println!("kumi doctor: ready ({warnings} warning{} for this app's optional targets)", if warnings == 1 { "" } else { "s" });
        }
    } else {
        println!("kumi doctor: {core_failed} required check{} failed", if core_failed == 1 { "" } else { "s" });
    }
}

fn esc(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn print_json(ok: bool, app: Option<&AppSummary>, checks: &[Check]) {
    let mut out = String::from("{");
    out.push_str(&format!(
        "\"ok\":{ok},\"kumi_version\":{},\"os\":{},\"arch\":{}",
        esc(env!("CARGO_PKG_VERSION")),
        esc(std::env::consts::OS),
        esc(std::env::consts::ARCH)
    ));
    if let Some(a) = app {
        out.push_str(&format!(
            ",\"app\":{{\"name\":{},\"database\":{},\"desktop\":{},\"mobile\":{},\"islands\":{}}}",
            esc(&a.name),
            esc(&a.database),
            a.has_desktop,
            a.has_mobile,
            a.has_islands
        ));
    }
    out.push_str(",\"checks\":[");
    for (i, c) in checks.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        out.push_str(&format!(
            "{{\"name\":{},\"category\":{},\"status\":{},\"detail\":{}",
            esc(c.name),
            esc(c.category),
            esc(c.status.as_str()),
            esc(&c.detail)
        ));
        if let Some(ref fix) = c.fix {
            out.push_str(&format!(",\"fix\":{}", esc(fix)));
        }
        out.push('}');
    }
    out.push_str("]}");
    println!("{out}");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_rustc_versions() {
        assert_eq!(parse_rustc_version("rustc 1.98.1 (48a229cea 2026-09-01)"), Some((1, 98)));
        assert_eq!(parse_rustc_version("rustc 2.0.0-nightly (deadbeef 2027-01-01)"), Some((2, 0)));
        assert_eq!(parse_rustc_version("not rustc"), None);
    }

    #[test]
    fn detects_app_pin_from_kumi_toml_or_dot_kumi_version() {
        let dir = crate::tmpkit::own(std::env::temp_dir().join(format!("kumi-doctor-pin-{}", std::process::id())));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("kumi.toml"), "name = \"demo\"\nschema = \"schema.sql\"\n").unwrap();
        std::fs::write(dir.join(".kumi-version"), "^0.1.36\n").unwrap();
        let app = detect_app(Some(&dir)).expect("app detected");
        assert_eq!(app.pin, Some((".kumi-version".to_string(), "^0.1.36".to_string())));

        std::fs::write(dir.join("kumi.toml"), "name = \"demo\"\nkumi = \">=0.1.36\"\nschema = \"schema.sql\"\n").unwrap();
        let app = detect_app(Some(&dir)).expect("app detected");
        assert_eq!(app.pin, Some(("kumi.toml".to_string(), ">=0.1.36".to_string())));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
