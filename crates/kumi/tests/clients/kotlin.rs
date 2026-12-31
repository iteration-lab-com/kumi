//! The Kotlin compiler, for the tests that compile a generated client and run it on a JVM.
//! Shared by the test files that have a Kotlin step (`#[path = "clients/kotlin.rs"]`).
use std::path::Path;
use std::process::Command;

/// A Kotlin compiler and the JVM it runs on.
pub struct Kotlinc {
    path: String,
    tool: fn(&str) -> Command,
}

fn runs(tool: fn(&str) -> Command, program: &str, arg: &str) -> bool {
    tool(program).arg(arg).output().is_ok_and(|o| o.status.success())
}

impl Kotlinc {
    /// The compiler `KUMI_KOTLINC` names (the path of a `kotlinc`), else the one on the
    /// PATH. `None` where there is none, or no `java` to run what it compiles: the caller
    /// says that it skipped. A compiler that was named and does not run is a failure, not a skip.
    /// `tool` starts an outside program with a temp folder the test binary owns.
    pub fn find(tool: fn(&str) -> Command) -> Option<Kotlinc> {
        let named = std::env::var("KUMI_KOTLINC").ok().filter(|k| !k.is_empty());
        if let Some(k) = &named {
            assert!(runs(tool, k, "-version"), "KUMI_KOTLINC names `{k}`, which does not run as a Kotlin compiler");
        }
        let path = named.unwrap_or_else(|| "kotlinc".to_string());
        (runs(tool, &path, "-version") && runs(tool, "java", "-version")).then_some(Kotlinc { path, tool })
    }

    /// What a test prints where `find` found nothing.
    pub fn skipped(what: &str) -> String {
        format!("skipped: kotlinc not found ({what}; KUMI_KOTLINC=<path of a kotlinc> names one that is not on the PATH)")
    }

    /// "2.1.21", from the line the compiler prints about itself.
    pub fn version(&self) -> String {
        let out =
            (self.tool)(&self.path).arg("-version").output().map(|o| format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr)));
        out.ok().and_then(|o| o.lines().find_map(|l| l.split("kotlinc-jvm ").nth(1).map(|v| v.split(' ').next().unwrap_or("").to_string()))).unwrap_or_default()
    }

    /// Compile `sources` (files in `dir`) into `dir/<jar>`. A warning fails it, as an error does.
    pub fn compile(&self, dir: &Path, sources: &[&str], jar: &str) -> (bool, String) {
        let out = (self.tool)(&self.path).args(sources).args(["-Werror", "-include-runtime", "-d", jar]).current_dir(dir).output().expect("run kotlinc");
        (out.status.success(), format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr)))
    }

    /// Run `dir/<jar>` with `args`. Whether it ended well, and everything it printed.
    pub fn run(&self, dir: &Path, jar: &str, args: &[&str]) -> (bool, String) {
        let out = (self.tool)("java").args(["-jar", jar]).args(args).current_dir(dir).output().expect("run java");
        (out.status.success(), format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr)))
    }
}
